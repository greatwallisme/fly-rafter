// Rust guideline compliant 2026-11-07
//! The connection supervisor (dsh `connection.ts` 1:1).
//!
//! One plugin-owned thread owns the generation lifecycle — connect,
//! handshake, sync, supervise the close signal, reconnect under bounded
//! exponential backoff with the stability-window budget, give up at the
//! cap — while the service-facing arms (tool bodies, resource answers,
//! event listeners) read the live generation snapshot.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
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
use fr_wire::services::McpRouteKind;

/// The `tools/list_changed` refresh rides this cache mode (dsh
/// `tools.ts:123` — every list is a full fetch, never cached).
pub const SYNC_CACHE_MODE_REFRESH: &str = "refresh";

/// The generation-close barrier (dsh `GENERATION_CLOSE_TIMEOUT_MS`).
pub const GENERATION_CLOSE_TIMEOUT_MS: u64 = 5_000;

/// The abort watcher's poll interval. A cancellation reaches the
/// in-flight request within one interval (the fr-tools `AbortWatcher`
/// cadence, so both carriers react on the same clock).
const ABORT_WATCH_INTERVAL: Duration = Duration::from_millis(50);

/// The staged image projection ceiling. A row is normally consumed by
/// its own project-content route; the bound keeps abandoned executions
/// from growing the table without limit.
const MAX_STAGED_PROJECTIONS: usize = 64;

/// How many degraded renders one connection reports before going quiet (a
/// long disconnect renders once per tool result; the sink must not flood
/// with the same line).
const MAX_DEGRADED_RENDER_REPORTS: usize = 3;

/// The seams the connection consumes (the fr-subagent `FakeSeams`
/// judgment: unit tests script every seam).
pub trait ConnSeams: Send + Sync + 'static {
    /// Registers one tool; answers the id or the refusal text.
    ///
    /// The scope names the owning session for a runtime mount (None for
    /// the static loader-row connection).
    ///
    /// # Errors
    ///
    /// The transport refusal or the registry's registration failure.
    fn register_tool(&self, registration: &Value, scope: Option<&str>) -> Result<String, String>;
    /// Detaches one tool by its registration id (idempotent).
    ///
    /// # Errors
    ///
    /// The transport refusal.
    fn unregister_tool(&self, id: &str) -> Result<(), String>;
    /// Announces this server to the hub; answers the routing triple
    /// (execute, render, project-content).
    ///
    /// # Errors
    ///
    /// The duplicate-server refusal, a transport refusal, or a
    /// malformed hub reply.
    fn hub_register(&self, server: &str, scope: Option<&str>) -> Result<(u32, u32, u32), String>;
    /// Withdraws the announcement.
    ///
    /// # Errors
    ///
    /// The transport refusal.
    fn hub_unregister(&self, server: &str, scope: Option<&str>) -> Result<(), String>;
    /// Publishes the `mcp:<server>` prompt section with the attributed
    /// instructions.
    ///
    /// # Errors
    ///
    /// The transport or registry refusal.
    fn register_section(&self, server: &str, text: &str, scope: Option<&str>)
    -> Result<(), String>;
    /// Removes the prompt section.
    ///
    /// # Errors
    ///
    /// The transport refusal.
    fn unregister_section(&self, server: &str, scope: Option<&str>) -> Result<(), String>;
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
        label: &str,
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
    /// Durably saves one decoded image; answers the attachment
    /// reference wire form.
    ///
    /// # Errors
    ///
    /// The store refusal: the detail text carries the
    /// `{"attachmentError": {"message", "code"}}` document.
    fn save_image(&self, input: &Value) -> Result<Value, String>;
    /// Reads one in-flight call's cancellation state through the tools
    /// `abort-state` read (`(aborted, timeout_code)`).
    ///
    /// A wire tool body cannot inspect the caller's signal in process
    /// (the dsh body reads `exec.signal` directly), so the connection
    /// polls this probe instead. An unknown or settled token answers
    /// `(false, None)` — the registry's no-op arm.
    fn abort_state(&self, token: u64) -> (bool, Option<String>);
    /// Resolves one model route's metadata (the dsh
    /// `llm.resolveModelInfo` arm the admission gate consumes).
    ///
    /// # Errors
    ///
    /// The transport refusal or an undecodable reply.
    fn resolve_model_info(&self, provider: &str, model: &str) -> Result<Value, String>;
}

/// One live generation's public state.
struct LiveGeneration {
    /// The bound transport (one per generation, dsh SDK contract).
    transport: Arc<dyn Transport>,
    /// The registered public tool names (rollback/unregister set). The
    /// set is swapped in place by a resync, so the generation identity
    /// (and the routing listener's guard) survives a tool refresh.
    tools: Mutex<Vec<McpTool>>,
    /// The server capabilities document from the initialize reply (the
    /// resync re-reads it so a server without the `tools` capability
    /// keeps its zero-tool generation).
    capabilities: Value,
    /// The attributed instructions (`### MCP server: ...`, or empty).
    instructions: String,
    /// When the generation finished connect + sync.
    connected_at: Instant,
}

/// One registered MCP tool's bridge facts.
#[derive(Debug, Clone)]
pub struct McpTool {
    /// The registry registration id (scope-qualified for a runtime
    /// mount), echoed by the withdrawal.
    pub registration_id: String,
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
    /// The first attempt's outcome once it settles (the dsh `ready`
    /// promise: it resolves on the first attempt only, whether that
    /// attempt succeeded or failed). Set exactly once by the supervisor;
    /// later reconnect attempts never touch it.
    startup: Option<StartupOutcome>,
}

/// One execution's staged image projection (the dsh `PreparedProjection`
/// twin): the canonical value, the render-time fallback content, and
/// the admission-projected model-facing blocks.
#[derive(Debug, Clone)]
struct StagedProjection {
    /// The canonical execute value (the raw-content guard anchor).
    value: Value,
    /// The render projection the dispatch stage computed (the
    /// content guard anchor).
    fallback: Value,
    /// The admission-projected model-facing blocks.
    content: Vec<Value>,
}

/// The supervisor's control state.
struct Control {
    /// The shutdown flag (dispose sets it, the thread exits).
    stopping: bool,
    /// The generation-down wakeup (the transport close signal).
    down: bool,
    /// The supervisor thread reached its end (the dispose barrier's
    /// signal — a join is then immediate).
    done: bool,
    /// A `tools/list_changed` notification is pending (the reader only
    /// sets the flag; the supervisor owns the resync so the request it
    /// issues can never wait on its own carrier thread).
    resync_pending: Arc<std::sync::atomic::AtomicBool>,
}

/// The connection supervisor.
pub struct Connection {
    /// The resolved configuration.
    config: ServerConfig,
    /// The frozen reconnect policy.
    policy: ResolvedReconnectPolicy,
    /// The consumed seams.
    seams: Arc<dyn ConnSeams>,
    /// The owning session scope of a runtime mount (`None` for the static
    /// loader-row connection).
    scope: Option<String>,
    /// The live snapshot.
    snapshot: Mutex<Snapshot>,
    /// The supervisor control.
    control: Mutex<Control>,
    /// The control wakeup.
    wakeup: Condvar,
    /// The dispose barrier (joins the supervisor thread).
    thread: Mutex<Option<JoinHandle<()>>>,
    /// The hub routing triple, allocated once on the first successful
    /// sync and reused across reconnects and resyncs. The hub refuses a
    /// second announcement of the same server, so re-registering per
    /// generation would fail every reconnect after the first.
    routes: Mutex<Option<(u32, u32, u32)>>,
    /// The per-request cancellation flags by tool call token. A call
    /// without a token carries no cancellation identity (a wire tool
    /// always has one; the absent case is a hand-built frame), so the
    /// map is keyed only by real tokens instead of collapsing them onto
    /// a shared zero slot.
    canceled: Mutex<std::collections::HashMap<u64, Arc<AtomicBool>>>,
    /// The staged image projections by execution token (the dsh
    /// `projections` `WeakMap` twin, served once by the project-content
    /// route).
    projections: Mutex<std::collections::HashMap<u64, StagedProjection>>,
    /// How many degraded renders already named themselves on the diagnostic
    /// sink (bounded diagnostics: a long disconnect can see one render per
    /// tool result, and the sink must not flood).
    degraded_render_reports: AtomicUsize,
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

/// The per-call cancellation watcher (the fr-tools `AbortWatcher` twin
/// for the MCP side): one plugin-owned thread per in-flight tool call,
/// polling the caller's signal through the tools `abort-state` read.
///
/// The thread never outlives its call — `disarm` joins it before the
/// execute route returns — so teardown needs no extra join.
struct AbortWatcher {
    /// The stop request the watcher polls.
    stop: Arc<AtomicBool>,
    /// The watcher thread (absent when the call carries no token).
    handle: Option<std::thread::JoinHandle<()>>,
}

impl AbortWatcher {
    /// Stops and joins the watcher.
    fn disarm(self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle {
            let () = handle.join().unwrap_or(());
        }
    }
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
        Self::start_scoped(config, policy, seams, None)
    }

    /// Starts the supervised connection with one owning session scope (the
    /// M3 ACP runtime mounts); `None` is the static loader-row form.
    #[must_use]
    pub fn start_scoped(
        config: ServerConfig,
        policy: ResolvedReconnectPolicy,
        seams: Arc<dyn ConnSeams>,
        scope: Option<String>,
    ) -> Arc<Self> {
        let connection = Arc::new(Self {
            config,
            policy,
            seams,
            scope,
            snapshot: Mutex::new(Snapshot {
                generation: None,
                instructions: String::new(),
                startup: None,
            }),
            control: Mutex::new(Control {
                stopping: false,
                down: false,
                done: false,
                resync_pending: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            }),
            wakeup: Condvar::new(),
            thread: Mutex::new(None),
            routes: Mutex::new(None),
            canceled: Mutex::new(std::collections::HashMap::new()),
            projections: Mutex::new(std::collections::HashMap::new()),
            degraded_render_reports: AtomicUsize::new(0),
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
        // The dsh `ready` promise settles once, on the first attempt,
        // whatever its outcome (connection.ts:351-357): a failed first
        // attempt reports its error even if a later reconnect succeeds
        // (otherwise `fail-on-startup-error` would be timing-dependent).
        // Poll the condvar without any backoff sleep: the supervisor
        // notifies on every state flip and on the first-attempt settle.
        let mut control = self
            .control
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            // Read the settled outcome into a local before judging it: the
            // lock guard must release before the branch arm runs.
            let settled = self
                .snapshot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .startup
                .clone();
            if let Some(outcome) = settled {
                return outcome;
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
        let tool = generation
            .tools
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .find(|tool| tool.public_name == name)
            .cloned();
        let Some(tool) = tool else {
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
            // A missing `arguments` is the empty object (the MCP default).
            Value::Null => json!({}),
            Value::Object(map) => Value::Object(map.clone()),
            other => {
                // A present-but-non-object `arguments` (the model emitted a
                // bare string/number/array) used to collapse silently into
                // `{}`, which reads identically to a missing field. Keep the
                // `{}` fallback (the dsh executor does the same so the server
                // can report the specific "missing required param" the model
                // learns from) but name it on the diagnostic sink.
                crate::diagnostics::line(format!(
                    "fr: mcp-client({}): tool \"{}\" received non-object arguments ({}) — sending {{}}",
                    self.config.server_name(),
                    tool.raw_name,
                    json_type_name(other),
                ));
                json!({})
            }
        };
        let cancel = self.cancel_flag_for(call);
        let watcher = self.arm_abort_watcher(
            call.get("token").and_then(Value::as_u64),
            Arc::clone(&cancel),
        );
        let outcome = crate::protocol::timed_request(
            generation.transport.as_ref(),
            "tools/call",
            json!({ "name": tool.raw_name, "arguments": args }),
            self.config.tool_call_timeout_ms(),
            &cancel,
        );
        watcher.disarm();
        self.release_cancel_flag(call);
        match outcome {
            Ok(result) => {
                let reply = validate_call_result(&result, &tool.raw_name);
                if reply.get("value").is_some()
                    && let Some(content) = result.get("content").and_then(Value::as_array)
                    && crate::admission::contains_image(content)
                {
                    self.stage_image_projection(&result, call, &tool.raw_name);
                }
                reply
            }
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

    /// Serves one tool-routing frame of the hub's allocated triple: the
    /// `kind` label selects the endpoint and an absent or unrecognized
    /// one is refused (the frame never carried a call to execute, so
    /// classifying it as one would run a call of the wrong shape).
    ///
    /// Shared by both connection shells so the two entries classify
    /// identically against the same [`fr_wire::services::McpRouteKind`]
    /// vocabulary.
    #[must_use]
    pub fn route_tool_frame(self: &Arc<Self>, kind: Option<&str>, frame: &Value) -> Value {
        match McpRouteKind::from_label(kind) {
            Some(McpRouteKind::Execute) => {
                let call = frame.get("call").cloned().unwrap_or_else(|| frame.clone());
                self.execute_tool(&call)
            }
            Some(McpRouteKind::Render) => self.render_tool(frame),
            Some(McpRouteKind::ProjectContent) => self.project_content_route(frame),
            None => wire::body_error("mcp-client: unknown tool route kind"),
        }
    }

    /// Serves one resource-routing frame: the `op.method` selects the
    /// resource operation and an unknown one is refused in the reply
    /// envelope shape the hub decodes (the tool-body error shape would
    /// decode as an undecodable envelope and lose the real text).
    #[must_use]
    pub fn route_resources_frame(self: &Arc<Self>, op: &Value) -> Value {
        let operation = match op.get("method").and_then(Value::as_str) {
            Some("resources/list") => ResourceOp::List,
            Some("resources/templates/list") => ResourceOp::Templates,
            Some("resources/read") => ResourceOp::Read,
            _ => {
                return json!({
                    "ok": false,
                    "error": "mcp-client: unknown resource operation",
                });
            }
        };
        let cursor = op.get("cursor").and_then(Value::as_str);
        let uri = op.get("uri").and_then(Value::as_str);
        self.resource_answer(operation, cursor, uri)
    }

    /// The raw tool name for one render frame's public name (the
    /// generation's tool table lookup; the frame's top-level `name` —
    /// the public name the registry registered — locates the raw name
    /// the dsh render closes over).
    ///
    /// The dsh render closes over the raw name, so it can never be absent.
    /// This wire face resolves it from the live generation instead, and a
    /// render that lands while the generation is down (the tools stay
    /// registered through a reconnect) or for a name the current generation
    /// no longer lists has no raw name to close over. A silent empty string
    /// produced `( returned no model-visible content)`, which reads as a
    /// genuine empty result; the fallback now reports itself on the
    /// diagnostic sink so the degraded line stays attributable.
    fn raw_name_for(self: &Arc<Self>, public_name: &str) -> String {
        let resolved = self.live_generation().and_then(|generation| {
            generation
                .tools
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .find(|tool| tool.public_name == public_name)
                .map(|tool| tool.raw_name.clone())
        });
        resolved.unwrap_or_else(|| {
            // Bounded like the undecodable-frame reports: a long disconnect
            // renders once per tool result, and an unbounded sink would
            // flood stderr with the same line.
            let seen = self.degraded_render_reports.fetch_add(1, Ordering::Relaxed);
            if seen < MAX_DEGRADED_RENDER_REPORTS {
                crate::diagnostics::line(format!(
                    "fr: mcp-client({}): render for \"{public_name}\" resolved no raw tool name \
                     (the live generation does not list it); the projected text is degraded",
                    self.config.server_name()
                ));
            }
            String::new()
        })
    }

    /// Serves one render route (`{"args", "value", "name"}`): the value
    /// is the canonical MCP result (`{"content", "structuredContent"?}`)
    /// and the projection is the dsh `createOutput.render` twin — one
    /// text block over `extractText(value.content, rawName)`. The dsh
    /// render ignores its `args` (the parameter is `_args`) and closes
    /// over the raw name; this wire face resolves that name from the
    /// frame's `name` key (the registry's public name, carried by the
    /// fr-tools render closure) instead of a closure.
    ///
    /// `structuredContent` stays on the canonical value (dsh spreads it
    /// into `value`, never into the rendered blocks), and images ride
    /// the separate `projectContent` route — the review's "structured
    /// branch" claim is the mcp-resources render (the hub side,
    /// `renderResourceResult`), already implemented there.
    #[must_use]
    pub fn render_tool(self: &Arc<Self>, frame: &Value) -> Value {
        let public_name = frame
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let raw_name = self.raw_name_for(public_name);
        let value = frame.get("value").cloned().unwrap_or(Value::Null);
        let content = value
            .get("content")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let text = crate::bridge_text::extract_text(&content, &raw_name);
        json!([{ "type": "text", "text": text }])
    }

    /// Serves one project-content route (`{"call", "result"}`): the
    /// dsh `projectContent` twin — the staged image projection answers
    /// exactly once when the settled result still carries the canonical
    /// value and the render-time fallback content; every guard failure
    /// answers `null` (the pipeline keeps the unprojected result).
    #[must_use]
    pub fn project_content_route(self: &Arc<Self>, frame: &Value) -> Value {
        let call = frame.get("call").cloned().unwrap_or(Value::Null);
        // A frame without a token has no execution identity: every
        // token-less call would share one slot and could collect another
        // call's projection. Answer the unprojected result instead.
        let Some(token) = call.get("token").and_then(Value::as_u64) else {
            return Value::Null;
        };
        let result = frame.get("result").cloned().unwrap_or(Value::Null);
        if result.get("kind").and_then(Value::as_str) != Some("success") {
            // A failed settlement still consumes the staged row: the
            // projection can never answer for it, and leaving it behind
            // leaks one entry per failed image-bearing call.
            let () = self
                .projections
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&token)
                .map_or((), |_| ());
            return Value::Null;
        }
        let staged = self
            .projections
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&token);
        let Some(staged) = staged else {
            return Value::Null;
        };
        if result.get("value") != Some(&staged.value)
            || result.get("content") != Some(&staged.fallback)
        {
            return Value::Null;
        }
        serde_json::to_value(&staged.content).unwrap_or(Value::Null)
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

    /// Stages the image admission projection for one image-bearing
    /// result (dsh `prepareImageProjection` 1:1): decode preflight,
    /// model-route gate, the `SAVE_IMAGE` save loop, and the ordered
    /// projection — cached under the execution token for the
    /// project-content route.
    fn stage_image_projection(&self, result: &Value, call: &Value, raw_name: &str) {
        let Some(content) = result.get("content").and_then(Value::as_array) else {
            return;
        };
        let mut decoded: Vec<crate::admission::DecodedImage> = Vec::new();
        let mut validation_errors = std::collections::BTreeMap::new();
        for (index, value) in content.iter().enumerate() {
            if value
                .as_object()
                .and_then(|object| object.get("type"))
                .and_then(Value::as_str)
                != Some("image")
            {
                continue;
            }
            match crate::admission::decode_image(value, index) {
                Ok(image) => decoded.push(image),
                Err(reason) => {
                    validation_errors.insert(index, reason);
                }
            }
        }
        let projected = if validation_errors.is_empty() {
            match self.resolve_image_admission(call) {
                Ok(()) => match self.save_image_batch(&decoded) {
                    Ok(by_index) => {
                        crate::admission::project_content(content, raw_name, |block, index| {
                            by_index.get(&index).map_or_else(
                                || {
                                    json!({
                                        "type": "text",
                                        "text": crate::admission::image_diagnostic(
                                            block,
                                            "another image in the same result was invalid",
                                        ),
                                    })
                                },
                                |reference| json!({ "type": "image", "attachment": reference }),
                            )
                        })
                    }
                    Err(reason) => Self::refuse_images(content, raw_name, &reason),
                },
                Err(reason) => Self::refuse_images(content, raw_name, &reason),
            }
        } else {
            crate::admission::project_content(content, raw_name, |block, index| {
                let reason = validation_errors
                    .get(&index)
                    .copied()
                    .unwrap_or("another image in the same result was invalid");
                json!({ "type": "text", "text": crate::admission::image_diagnostic(block, reason) })
            })
        };
        let mut value = json!({ "content": content });
        if let Some(structured) = result.get("structuredContent") {
            value["structuredContent"] = structured.clone();
        }
        let fallback = json!([{
            "type": "text",
            "text": crate::bridge_text::extract_text(content, raw_name),
        }]);
        // Only a token-bearing call can be served by the project-content
        // route; staging a token-less one would land in a slot nobody
        // reads (and, before the key fix, collide on zero).
        let Some(token) = call.get("token").and_then(Value::as_u64) else {
            return;
        };
        let mut projections = self
            .projections
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Bound the table: an entry is normally consumed by its own
        // project-content route, so a large table means abandoned
        // executions. Evicting the oldest insertion keeps memory bounded
        // without ever dropping the row being staged.
        if projections.len() >= MAX_STAGED_PROJECTIONS {
            let oldest = projections.keys().min().copied();
            let () = oldest.map_or((), |oldest| {
                let () = projections.remove(&oldest).map_or((), |_| ());
            });
        }
        projections.insert(
            token,
            StagedProjection {
                value,
                fallback,
                content: projected,
            },
        );
    }

    /// Projects every image as its refusal text with one shared reason
    /// (the dsh admission-refusal arms).
    fn refuse_images(content: &[Value], raw_name: &str, reason: &str) -> Vec<Value> {
        crate::admission::project_content(
            content,
            raw_name,
            |block, _index| json!({ "type": "text", "text": crate::admission::image_diagnostic(block, reason) }),
        )
    }

    /// The model-route gate (dsh `resolveImageAdmission`): the call's
    /// route resolves through the llm face, the route must declare
    /// image input, and the caller's cancellation must not be set.
    ///
    /// # Errors
    ///
    /// The verbatim refusal reason.
    fn resolve_image_admission(&self, call: &Value) -> Result<(), String> {
        let route = call.get("route");
        let provider = route
            .and_then(|value| value.get("provider"))
            .and_then(Value::as_str);
        let model = route
            .and_then(|value| value.get("model"))
            .and_then(Value::as_str);
        let (Some(provider), Some(model)) = (provider, model) else {
            return Err("the current model route could not be resolved".to_owned());
        };
        let info = self
            .seams
            .resolve_model_info(provider, model)
            .map_err(|_error| "the current model route could not be verified".to_owned())?;
        let admits_image = info
            .get("inputModalities")
            .and_then(Value::as_array)
            .is_some_and(|modalities| {
                modalities
                    .iter()
                    .any(|modality| modality.as_str() == Some("image"))
            });
        if !admits_image {
            return Err(format!("model \"{model}\" does not declare image input"));
        }
        if self
            .cancel_flag_for(call)
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err("the tool call was canceled before image storage".to_owned());
        }
        Ok(())
    }

    /// The `SAVE_IMAGE` save loop (the dsh `saveImages` batch twin): one
    /// save per decoded image; any refusal aborts the batch and every
    /// image projects as text.
    ///
    /// # Errors
    ///
    /// The batch refusal reason.
    fn save_image_batch(
        &self,
        decoded: &[crate::admission::DecodedImage],
    ) -> Result<std::collections::BTreeMap<usize, Value>, String> {
        let mut by_index = std::collections::BTreeMap::new();
        for image in decoded {
            let payload = json!({
                "data": image.data,
                "mediaType": image.media_type,
            });
            let reference = self
                .seams
                .save_image(&payload)
                .map_err(|detail| save_refusal_reason(&detail))?;
            by_index.insert(image.index, reference);
        }
        Ok(by_index)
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
    /// dsh `dispose` semantics, close barrier included). The join is
    /// bounded by [`GENERATION_CLOSE_TIMEOUT_MS`]: a supervisor parked in
    /// a handshake or `tools/list` must never wedge host teardown, so an
    /// expired barrier detaches the thread and reports the dsh
    /// incomplete-disposal line instead.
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
            if self.await_supervisor() {
                let () = thread.join().unwrap_or(());
            } else {
                crate::diagnostics::line(format!(
                    "fr: mcp-client({}): transport closure could not be confirmed during disposal — server shutdown may be incomplete",
                    self.config.server_name()
                ));
            }
        }
        if let Some(generation) = &generation {
            self.unregister_generation_tools(generation);
        }
        self.withdraw_hub();
        let () = self
            .seams
            .unregister_section(self.config.server_name(), self.scope.as_deref())
            .unwrap_or(());
    }

    /// Waits up to the generation-close barrier for the supervisor thread
    /// to reach its end; answers whether it did.
    fn await_supervisor(&self) -> bool {
        let deadline = Instant::now() + Duration::from_millis(GENERATION_CLOSE_TIMEOUT_MS);
        loop {
            {
                let control = self
                    .control
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if control.done {
                    return true;
                }
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            // The waited guard unlocks immediately; the predicate is
            // re-checked under a fresh lock on the next iteration.
            let control = self
                .control
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            drop(
                self.wakeup
                    .wait_timeout(control, deadline - now)
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            );
        }
    }

    /// Withdraws every tool the generation still owns (the dispose,
    /// give-up, and rollback arms share this).
    fn unregister_generation_tools(&self, generation: &LiveGeneration) {
        let tools = generation
            .tools
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for tool in tools.iter() {
            let () = self
                .seams
                .unregister_tool(&tool.registration_id)
                .unwrap_or(());
        }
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
    ///
    /// A frame without a token has no cancellation identity: it gets a
    /// detached flag no probe can ever set, so the call rides its own
    /// deadline instead of sharing a zero slot with every other
    /// token-less frame.
    fn cancel_flag_for(&self, call: &Value) -> Arc<AtomicBool> {
        let Some(token) = call.get("token").and_then(Value::as_u64) else {
            return Arc::new(AtomicBool::new(false));
        };
        Arc::clone(
            self.canceled
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entry(token)
                .or_default(),
        )
    }

    /// Drops one settled call's cancellation flag (the entry exists only
    /// for the call's flight; leaving it behind leaks one map row per
    /// invocation forever).
    fn release_cancel_flag(&self, call: &Value) {
        let Some(token) = call.get("token").and_then(Value::as_u64) else {
            return;
        };
        let () = self
            .canceled
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&token)
            .map_or((), |_| ());
    }

    /// Arms one watcher that polls the caller's signal through the tools
    /// `abort-state` read and flips `flag` when the caller canceled.
    ///
    /// A wire tool body cannot inspect the caller's signal in process
    /// (the dsh body reads `exec.signal` directly), so the cancellation
    /// arrives through the read-only probe. The watcher is scoped to the
    /// one call and joins before the call returns; the transport's own
    /// `canceled` predicate then ends the in-flight request immediately
    /// instead of at its deadline.
    fn arm_abort_watcher(
        self: &Arc<Self>,
        token: Option<u64>,
        flag: Arc<AtomicBool>,
    ) -> AbortWatcher {
        let seams = Arc::clone(&self.seams);
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let handle = token.and_then(|token| {
            std::thread::Builder::new()
                .name("fr-mcp-abort-watcher".to_owned())
                .spawn(move || {
                    while !thread_stop.load(Ordering::Acquire) {
                        if seams.abort_state(token).0 {
                            flag.store(true, Ordering::SeqCst);
                            break;
                        }
                        let _outcome = fr_timeout::WaitToken::new().wait_for(ABORT_WATCH_INTERVAL);
                    }
                })
                .ok()
        });
        AbortWatcher { stop, handle }
    }

    /// The supervisor thread body: the full generation state machine.
    fn run(self: &Arc<Self>) {
        let mut failed_attempts = 0_u64;
        let mut connected_at: Option<Instant> = None;
        let mut first_settled = false;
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
            let outcome = self.attempt(&mut failed_attempts, &mut connected_at);
            match outcome {
                AttemptOutcome::Live(live) => {
                    let mut snapshot = self
                        .snapshot
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    snapshot.generation = Some(Arc::clone(&live));
                    snapshot.instructions.clone_from(&live.instructions);
                    drop(snapshot);
                    self.wakeup.notify_all();
                    // Settle the startup await on the first attempt only
                    // (the dsh `ready` promise); a later attempt never
                    // rewrites it. The settle runs AFTER the commit: dsh
                    // resolves `ready` from a microtask after
                    // `connectGeneration` fully finished, so a ready
                    // observer always sees the committed generation.
                    if !first_settled {
                        first_settled = true;
                        self.settle_startup(&AttemptOutcome::Live(Arc::clone(&live)));
                    }
                    self.wait_until_down();
                }
                AttemptOutcome::Failed { reason } => {
                    // The dsh `connection attempt failed` warn
                    // (`connection.ts:328`): every failed attempt under a live
                    // supervisor reports its reason, so a default (fail-soft)
                    // activation that keeps retrying is never silent and an
                    // operator can tell why zero tools are registered.
                    if !self
                        .control
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .stopping
                    {
                        crate::diagnostics::line(format!(
                            "fr: mcp-client({}): connection attempt failed: {reason}",
                            self.config.server_name()
                        ));
                    }
                    self.wakeup.notify_all();
                    // Same ordering as the Live arm: the first attempt
                    // settles only after this attempt's state (the log
                    // line, the give-up when it fires) is in place.
                    if !first_settled {
                        first_settled = true;
                        self.settle_startup(&AttemptOutcome::Failed {
                            reason: reason.clone(),
                        });
                    }
                    if !self.schedule_or_stop(&mut failed_attempts, &mut connected_at) {
                        break;
                    }
                }
            }
        }
        {
            let mut control = self
                .control
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            control.done = true;
        }
        self.wakeup.notify_all();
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
                return AttemptOutcome::Failed { reason: error };
            }
        };
        let handshake_result = handshake(transport.as_ref());
        let handshake = match handshake_result {
            Ok(handshake) => handshake,
            Err(error) => {
                transport.close();
                let reason = error.to_string();
                return AttemptOutcome::Failed { reason };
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
            let reason = format!(
                "mcp-client({}): server instructions exceed maxInstructionBytes ({})",
                self.config.server_name(),
                self.config.max_instruction_bytes()
            );
            return AttemptOutcome::Failed { reason };
        }
        let transport_for_sync = Arc::clone(&transport);
        // The previous generation's registrations feed the swap's
        // dispose-first phase (dsh carries the disposers across
        // generations the same way): on a reconnect the old set is
        // still live in the registry, and the fetch just succeeded.
        let previous = self
            .snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .generation
            .as_ref()
            .map(|live| {
                live.tools
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone()
            });
        let tools = match self.sync_build(&transport_for_sync, &handshake.capabilities, previous) {
            Ok(tools) => tools,
            Err(error) => {
                transport.close();
                return AttemptOutcome::Failed { reason: error };
            }
        };
        // Publish the built generation (the supervisor commits it into
        // the snapshot on the `Live` arm).
        let generation = Arc::new(LiveGeneration {
            transport,
            tools: Mutex::new(tools),
            capabilities: handshake.capabilities,
            instructions,
            connected_at: Instant::now(),
        });
        *connected_at = Some(generation.connected_at);
        if *failed_attempts > 0 {
            crate::diagnostics::line(format!(
                "fr: mcp-client({}): reconnected and re-synced tools (attempt {}/{})",
                self.config.server_name(),
                *failed_attempts,
                self.policy.max_attempts
            ));
        }
        *failed_attempts = 0;
        self.arm_transport_signals(&generation);
        AttemptOutcome::Live(generation)
    }

    /// Arms the generation's transport signals: the `tools/list_changed`
    /// listener raises the resync flag (it runs on the transport reader,
    /// which can never answer its own request), and the death hook wakes
    /// the supervisor. Both arms only act while this exact generation
    /// stays live, so a stale transport's late signal can never park or
    /// refresh a fresh generation.
    fn arm_transport_signals(self: &Arc<Self>, generation: &Arc<LiveGeneration>) {
        let connection = Arc::downgrade(self);
        let generation_key = Arc::as_ptr(generation) as usize;
        let resync_pending = Arc::clone(
            &self
                .control
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .resync_pending,
        );
        generation
            .transport
            .set_listener(Arc::new(move |method, _params| {
                if method != crate::protocol::NOTIFICATION_TOOLS_LIST_CHANGED {
                    return;
                }
                let Some(connection) = connection.upgrade() else {
                    return;
                };
                let still_current = connection
                    .live_generation()
                    .is_some_and(|live| Arc::as_ptr(&live) as usize == generation_key);
                if !still_current {
                    return;
                }
                resync_pending.store(true, std::sync::atomic::Ordering::SeqCst);
                connection.wakeup.notify_all();
            }));
        let connection = Arc::downgrade(self);
        generation.transport.set_down_hook(Box::new(move || {
            let Some(connection) = connection.upgrade() else {
                return;
            };
            let still_current = connection
                .live_generation()
                .is_some_and(|live| Arc::as_ptr(&live) as usize == generation_key);
            if !still_current {
                return;
            }
            let mut control = connection
                .control
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            control.down = true;
            drop(control);
            connection.wakeup.notify_all();
        }));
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
                self.seams.spawn_stdio(
                    command,
                    args,
                    &scrubbed,
                    cwd.as_deref(),
                    self.config.server_name(),
                )
            }
            ServerConfig::StreamableHttp { url, headers, .. } => self.seams.open_http(url, headers),
        }
    }

    /// The two-phase tool synchronization (dsh `tools.ts:113-162`):
    /// fetches the complete next generation off-registry, then swaps it
    /// in. The swap disposes the previous generation FIRST and registers
    /// the next one second (dsh `tools.ts:139-141`): the registry
    /// refuses a second registration of a live name, so a
    /// register-before-dispose order would turn every resync and every
    /// reconnect of the same server into a duplicate-name conflict that
    /// withdraws the whole server's tools. A fetch-phase failure leaves
    /// the previous generation untouched (dsh `tools.ts:96-99`); a
    /// registration conflict after the dispose rolls the partial set
    /// back (dsh `tools.ts:143-156`).
    ///
    /// `previous` is the tool set the last generation left registered
    /// (`None` on the initial sync); it is consumed by the swap. The
    /// hub routing triple is allocated once per connection and reused
    /// across reconnect and resync syncs: the hub rejects a second
    /// announcement of the same server (`duplicate_server_error`), so
    /// re-announcing per generation would make every reconnect fail.
    fn sync_build(
        self: &Arc<Self>,
        transport: &Arc<dyn Transport>,
        capabilities: &Value,
        previous: Option<Vec<McpTool>>,
    ) -> Result<Vec<McpTool>, String> {
        // Phase 1: the complete next generation, built off-registry.
        let listed = if capabilities.get("tools").is_some() {
            list_tools(
                transport.as_ref(),
                self.config.tool_call_timeout_ms(),
                &Arc::new(AtomicBool::new(false)),
            )
            .map_err(|error| format!("mcp-client({}): {error}", self.config.server_name()))?
        } else {
            Vec::new()
        };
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
        // Phase 2: swap — dispose the previous generation, then register
        // the new set (dsh order; see the doc comment). The hub routing
        // triple is allocated once per connection and reused across
        // reconnect and resync syncs: the hub rejects a second
        // announcement of the same server (`duplicate_server_error`), so
        // re-announcing per generation would make every reconnect fail.
        let (execute_method, render_method, project_method) = self.ensure_routes()?;
        if let Some(previous) = previous {
            for tool in &previous {
                let () = self
                    .seams
                    .unregister_tool(&tool.registration_id)
                    .unwrap_or(());
            }
        }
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
                project_method,
            );
            match self
                .seams
                .register_tool(&registration, self.scope.as_deref())
            {
                Ok(registration_id) => registered.push(McpTool {
                    registration_id,
                    public_name,
                    raw_name,
                    task_required,
                    structured,
                }),
                Err(error) => {
                    for name in &registered {
                        let () = self
                            .seams
                            .unregister_tool(&name.registration_id)
                            .unwrap_or(());
                    }
                    return Err(format!(
                        "mcp-client({}): tool registration failed, no tools registered: {error}",
                        self.config.server_name()
                    ));
                }
            }
        }
        Ok(registered)
    }

    /// The list-changed resync (dsh `syncTools` phase 2, `tools.ts:141-162`):
    /// builds the next set off-registry, then swaps it into the live
    /// generation. The dispose of the previous set happens inside the
    /// swap, after the fetch succeeded and before the next registrations
    /// (dsh `tools.ts:139-141`) — the registry refuses a second
    /// registration of a live name, so the register-first order this
    /// resync once used would fail every refresh that kept a tool name.
    /// A fetch failure throws before the dispose, so the previous set
    /// stays live (dsh `tools.ts:96-99`). The generation identity
    /// survives, so the routing listener's guard keeps matching.
    fn resync(self: &Arc<Self>, live: &Arc<LiveGeneration>) -> Result<(), String> {
        let previous = live
            .tools
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let fresh = self.sync_build(&live.transport, &live.capabilities, Some(previous))?;
        *live
            .tools
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = fresh;
        Ok(())
    }

    /// The hub announcement, allocated once per connection: the first
    /// call announces the server and caches the routing triple; later
    /// calls answer the cached triple so a reconnect or resync never
    /// trips the hub's duplicate-server refusal.
    ///
    /// # Errors
    ///
    /// The duplicate-server refusal or the transport refusal from the
    /// first announcement.
    fn ensure_routes(&self) -> Result<(u32, u32, u32), String> {
        {
            let routes = self
                .routes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(triple) = *routes {
                return Ok(triple);
            }
        }
        // The announcement runs outside the lock: it is a cross-plugin
        // call, and holding the routing lock across it would serialize
        // every tool registration behind the hub.
        let triple = self
            .seams
            .hub_register(self.config.server_name(), self.scope.as_deref())
            .map_err(|error| format!("mcp-client({}): {error}", self.config.server_name()))?;
        *self
            .routes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(triple);
        Ok(triple)
    }

    /// Withdraws the hub announcement when one is outstanding (the
    /// give-up and dispose arms); an absent announcement is a no-op.
    fn withdraw_hub(&self) {
        let outstanding = self
            .routes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
            .is_some();
        if outstanding {
            let () = self
                .seams
                .hub_unregister(self.config.server_name(), self.scope.as_deref())
                .unwrap_or(());
        }
    }

    /// Waits until the live generation goes down or dispose arrives.
    fn wait_until_down(self: &Arc<Self>) {
        loop {
            let mut control = self
                .control
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if control.stopping || control.down {
                control.down = false;
                return;
            }
            if control
                .resync_pending
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                drop(control);
                self.run_pending_resync();
                continue;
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

    /// Runs one queued `tools/list_changed` resync on the supervisor
    /// thread (never the transport reader): a failed refresh keeps the
    /// previous tool set live and surfaces one diagnostic.
    fn run_pending_resync(self: &Arc<Self>) {
        let Some(live) = self.live_generation() else {
            return;
        };
        if let Err(error) = self.resync(&live) {
            crate::diagnostics::line(format!(
                "fr: mcp-client({}): tool re-sync failed: {error}",
                self.config.server_name()
            ));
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
            && at.elapsed()
                >= Duration::from_millis(crate::protocol::saturating_millis(
                    self.policy.max_delay_ms,
                ))
        {
            *failed_attempts = 0;
        }
        *connected_at = None;
        *failed_attempts += 1;
        if *failed_attempts > self.policy.max_attempts {
            // Give up for good: the durable disposal the operator-facing
            // line advertises — every registered tool, the instructions
            // section, and the hub announcement (dsh `scheduleReconnect`'s
            // give-up arm).
            crate::diagnostics::line(format!(
                "fr: mcp-client({}): giving up after {} consecutive failed reconnect attempts — tools unregistered; reload the plugin or restart the Host to reconnect",
                self.config.server_name(),
                self.policy.max_attempts
            ));
            self.give_up_disposal();
            return false;
        }
        let delay = Duration::from_millis(crate::protocol::saturating_millis(
            self.policy.delay_after(*failed_attempts),
        ));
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

    /// The give-up disposal (dsh `scheduleReconnect`'s terminal arm):
    /// detaches every registered tool, withdraws the hub announcement,
    /// removes the instructions section, and clears the snapshot.
    fn give_up_disposal(&self) {
        let generation = self
            .snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .generation
            .take();
        if let Some(generation) = &generation {
            generation.transport.close();
            self.unregister_generation_tools(generation);
        }
        let mut snapshot = self
            .snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        snapshot.generation = None;
        snapshot.instructions = String::new();
        drop(snapshot);
        self.withdraw_hub();
        let () = self
            .seams
            .unregister_section(self.config.server_name(), self.scope.as_deref())
            .unwrap_or(());
    }

    /// Settles the startup await with the first attempt's outcome (the
    /// dsh `ready` semantics): a live generation answers no error, a
    /// failed attempt answers its reason. Wakes every startup waiter.
    fn settle_startup(&self, outcome: &AttemptOutcome) {
        let startup = match outcome {
            AttemptOutcome::Live(_) => StartupOutcome { error: None },
            AttemptOutcome::Failed { reason } => StartupOutcome {
                error: Some(reason.clone()),
            },
        };
        self.snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .startup = Some(startup);
        self.wakeup.notify_all();
    }
}

/// The attempt outcome the supervisor loop consumes.
enum AttemptOutcome {
    /// The generation went live.
    Live(Arc<LiveGeneration>),
    /// The attempt failed (the reconnect policy decides next); the
    /// reason feeds the per-attempt diagnostic the loop emits.
    Failed {
        /// The attempt's failure text (the dsh `String(error)`).
        reason: String,
    },
}

/// The JSON type word one non-object value carries (for the diagnostic
/// that names a collapsed `arguments` field).
const fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Maps one save-loop refusal detail onto the dsh batch reason:
/// caller-correctable admission codes name the store's message, every
/// other failure rides the storage arm.
fn save_refusal_reason(detail: &str) -> String {
    let parsed: Value = serde_json::from_str(detail).unwrap_or(Value::Null);
    let error = parsed.get("attachmentError");
    let code = error
        .and_then(|value| value.get("code"))
        .and_then(Value::as_str);
    let admission = code.is_some_and(crate::admission::is_admission_code);
    if admission
        && let Some(message) = error
            .and_then(|value| value.get("message"))
            .and_then(Value::as_str)
    {
        return format!("image admission rejected the result: {message}");
    }
    "durable image storage rejected the result".to_owned()
}

/// Validates one `CallToolResult` (the dsh `specTypeSchemas.CallToolResult`
/// twin) and maps it onto the body reply. The advertised `outputSchema`
/// arm is enforced downstream by the tool registry's output validation.
fn validate_call_result(result: &Value, raw_name: &str) -> Value {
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

#[cfg(test)]
mod tests;
