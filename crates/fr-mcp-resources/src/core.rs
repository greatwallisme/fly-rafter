// Rust guideline compliant 2026-11-07
//! The resource hub domain: the active-server registry, the three
//! shared resource tools' lifecycle, the prompt-section text, and the
//! waterfall routing of resource requests to the owning connection.
//!
//! The registry is realm-keyed by structure (the dsh `ScopedLayers`
//! judgment): M1 carries the single ambient realm
//! ([`GLOBAL_REALM`]); the per-realm map shape leaves the agent-scoped
//! extension point without a second implementation pass.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use fr_wire::content::{ContentBlock, KnownContentBlock};
use serde_json::{Value, json};

use crate::outbound::Outbound;
use crate::wire::{
    self, McpRouteKind, ReplyEnvelope, duplicate_server_error, unavailable_server_error,
};

/// The ambient realm key (M1 carries global MCP servers only; the
/// agent-scoped extension adds realm selection without reshaping the
/// registry, the dsh `ScopedLayers` structure judgment).
pub type RealmKey = u64;

/// The one realm M1 exercises.
pub const GLOBAL_REALM: RealmKey = 0;

/// One server-registry key: the realm and the owning session scope
/// (`None` is the shared loader-row namespace).
type ServerScope = (RealmKey, Option<String>);

/// One allocated route's owner: the server and its session scope.
type RouteOwner = (String, Option<String>);

/// The seams the hub consumes (the fr-subagent `FakeSeams` judgment:
/// unit tests script every seam; production wires the outbound clients).
pub trait HubSeams: Send + Sync + 'static {
    /// Registers one tool document; the reply must carry its id.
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
    /// Runs one waterfall dispatch and returns the settled chain value.
    ///
    /// # Errors
    ///
    /// The dispatch transport failure.
    fn route_resources_request(&self, payload: &[u8]) -> Result<Vec<u8>, String>;
    /// Runs one waterfall dispatch on the tool-routing event.
    ///
    /// # Errors
    ///
    /// The dispatch transport failure.
    fn route_tool_call(&self, payload: &[u8]) -> Result<Vec<u8>, String>;
}

/// The production seams over the copied vtable.
#[derive(Debug, Clone, Copy)]
pub struct RealSeams(Outbound);

impl RealSeams {
    /// One seam set over one outbound vtable.
    #[must_use]
    pub const fn new(outbound: Outbound) -> Self {
        Self(outbound)
    }
}

impl HubSeams for RealSeams {
    fn register_tool(&self, registration: &Value) -> Result<(), String> {
        crate::outbound::register_tool(&self.0, registration)
    }

    fn unregister_tool(&self, name: &str) -> Result<(), String> {
        crate::outbound::unregister_tool(&self.0, name)
    }

    fn route_resources_request(&self, payload: &[u8]) -> Result<Vec<u8>, String> {
        self.0
            .dispatch_waterfall(wire::EVENT_RESOURCES_REQUEST, payload)
            .map_err(|(_, detail)| Outbound::message_of(&detail))
    }

    fn route_tool_call(&self, payload: &[u8]) -> Result<Vec<u8>, String> {
        self.0
            .dispatch_waterfall(wire::EVENT_TOOLS_ROUTE, payload)
            .map_err(|(_, detail)| Outbound::message_of(&detail))
    }
}

/// One queued resource request waiting for its routed reply.
struct Job {
    /// The `{server, op}` / `{server, kind, ...}` document broadcast to
    /// the connections.
    payload: Vec<u8>,
    /// Whether the job rides the tool-routing event (else resources).
    via_tools: bool,
    /// The completion channel back to the blocked tool call.
    done: std::sync::mpsc::Sender<Vec<u8>>,
}

/// The dispatcher's shared queue state.
struct QueueState {
    /// The pending jobs, FIFO.
    jobs: VecDeque<Job>,
    /// The shutdown flag (teardown sets it, the worker exits).
    stopping: bool,
}

/// The shared queue: the hub's foreign entries push, the worker pops.
type SharedQueue = Arc<(Mutex<QueueState>, Condvar)>;

/// The waterfall routing worker: one plugin-owned thread pulls jobs and
/// dispatches them (the v5 `dispatch` plugin-owned-thread rule; the
/// per-instance lock serializes foreign entries, so no `REQUEST` call
/// can race this hub's teardown — the worker always drains first).
struct Dispatcher {
    /// The queue and its wait predicate.
    shared: SharedQueue,
    /// The worker handle, joined at `stop`.
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl Dispatcher {
    /// Spawns the worker over one seam set.
    fn spawn(seams: Arc<dyn HubSeams>) -> Self {
        let shared: SharedQueue = Arc::new((
            Mutex::new(QueueState {
                jobs: VecDeque::new(),
                stopping: false,
            }),
            Condvar::new(),
        ));
        let thread_shared = Arc::clone(&shared);
        let worker = std::thread::spawn(move || {
            loop {
                let job = {
                    let mut guard = thread_shared
                        .0
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    loop {
                        if guard.stopping {
                            break None;
                        }
                        if let Some(job) = guard.jobs.pop_front() {
                            break Some(job);
                        }
                        guard = thread_shared
                            .1
                            .wait(guard)
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                    }
                };
                let Some(job) = job else {
                    break;
                };
                let reply = if job.via_tools {
                    seams.route_tool_call(&job.payload)
                } else {
                    seams.route_resources_request(&job.payload)
                }
                .unwrap_or_else(|error| {
                    serde_json::to_vec(&ReplyEnvelope::failure(error))
                        .unwrap_or_else(|_| br#"{"ok":false,"error":"route failed"}"#.to_vec())
                });
                let () = job.done.send(reply).unwrap_or(());
            }
        });
        Self {
            shared,
            worker: Mutex::new(Some(worker)),
        }
    }

    /// Queues one payload and blocks until the routed reply lands (or
    /// the dispatcher stopped, answering a fail-closed envelope).
    fn round_trip(&self, payload: &[u8], via_tools: bool) -> Vec<u8> {
        let (tx, rx) = std::sync::mpsc::channel();
        {
            let mut guard = self
                .shared
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if guard.stopping {
                return serde_json::to_vec(&ReplyEnvelope::failure(
                    "mcp-resources: the hub is shutting down".to_owned(),
                ))
                .unwrap_or_else(|_| br#"{"ok":false,"error":"shutting down"}"#.to_vec());
            }
            guard.jobs.push_back(Job {
                payload: payload.to_vec(),
                via_tools,
                done: tx,
            });
        }
        self.shared.1.notify_one();
        rx.recv().unwrap_or_else(|_| {
            br#"{"ok":false,"error":"mcp-resources: the routing worker is gone"}"#.to_vec()
        })
    }

    /// Stops the worker and joins it (teardown; runs under the
    /// per-instance lock, so no job can be in flight).
    fn stop(&self) {
        {
            let mut guard = self
                .shared
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.stopping = true;
        }
        self.shared.1.notify_all();
        let worker = self
            .worker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(worker) = worker {
            let () = worker.join().unwrap_or(());
        }
    }
}

/// The hub domain: the realm-keyed server registry plus the shared
/// tools' lifecycle, served by one dispatcher.
pub struct ResourceHub {
    /// The consumed seams (tool registration + waterfall routing).
    seams: Arc<dyn HubSeams>,
    /// The active server names per (realm, session scope): the
    /// session-less key carries the static loader-row connections, a
    /// Some key carries one ACP session's runtime mounts (names are unique
    /// within a key only, the dsh independent-session namespace).
    servers: Mutex<BTreeMap<ServerScope, BTreeSet<String>>>,
    /// The dynamically allocated tool-routing methods (method -> owner
    /// server and its session scope).
    routes: Mutex<BTreeMap<u32, RouteOwner>>,
    /// The next tool-routing method (monotonic, never reused).
    next_method: Mutex<u32>,
    /// Whether the three shared tools currently ride the registry.
    tools_live: Mutex<bool>,
    /// The waterfall routing worker.
    dispatcher: Dispatcher,
}

impl std::fmt::Debug for ResourceHub {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct("ResourceHub").finish_non_exhaustive()
    }
}

/// The allocated tool-routing triple one registration receives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AllocatedRoute {
    /// The execute endpoint method (the tool body routes).
    pub execute_method: u32,
    /// The render endpoint method (the result projection routes).
    pub render_method: u32,
    /// The project-content endpoint method (the admission projection
    /// routes; the dsh `projectContent` twin).
    pub project_method: u32,
}

impl ResourceHub {
    /// One hub over one seam set; the dispatcher worker starts now.
    #[must_use]
    pub fn new(seams: Arc<dyn HubSeams>) -> Self {
        Self {
            dispatcher: Dispatcher::spawn(Arc::clone(&seams)),
            seams,
            servers: Mutex::new(BTreeMap::new()),
            routes: Mutex::new(BTreeMap::new()),
            next_method: Mutex::new(wire::METHOD_TOOL_ROUTE_BASE),
            tools_live: Mutex::new(false),
        }
    }

    /// The production hub over one outbound vtable.
    #[must_use]
    pub fn over(outbound: Outbound) -> Self {
        Self::new(Arc::new(RealSeams::new(outbound)))
    }

    /// Announces one server: registers the shared tools on the realm's
    /// first server, reserves the name (the dsh active-server-name
    /// semantics; the hub registry is the cross-instance guard, zero
    /// statics), and allocates the tool-routing method pair.
    ///
    /// # Errors
    ///
    /// The verbatim duplicate refusal, or a tool-registration refusal
    /// (the partially attached tools unwind before the error returns).
    pub fn register(&self, realm: RealmKey, server: &str) -> Result<AllocatedRoute, String> {
        self.register_scoped(realm, None, server)
    }

    /// Announces one session-scoped server (the M3 ACP runtime mounts):
    /// the name is unique within the session only, so independent sessions
    /// may mount the same server namespace.
    ///
    /// # Errors
    ///
    /// The duplicate refusal within the same scope, or a tool-registration
    /// refusal.
    pub fn register_scoped(
        &self,
        realm: RealmKey,
        session: Option<&str>,
        server: &str,
    ) -> Result<AllocatedRoute, String> {
        let scope = (realm, session.map(str::to_owned));
        let mut servers = self
            .servers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let names = servers.entry(scope.clone()).or_default();
        if names.contains(server) {
            return Err(duplicate_server_error(server));
        }
        names.insert(server.to_owned());
        drop(servers);
        // The shared-tool attachment is a cross-plugin registration, so it
        // must run *outside* the registry lock: a registration callback
        // that re-entered the hub would otherwise deadlock on `servers`
        // (the 8b `reentrancy_cycle` lesson; `fr-shell`/`fr-tools` hold the
        // same rule). The seam is idempotent (`tools_live` gates it), so
        // every register may call it; a refusal rolls the reservation back
        // and leaves no half-announced server behind.
        if let Err(error) = self.attach_tools() {
            self.withdraw_reservation(&scope, server);
            return Err(error);
        }
        let (execute_method, render_method, project_method) = {
            let mut next = self
                .next_method
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let execute_method = *next;
            *next += 3;
            drop(next);
            (execute_method, execute_method + 1, execute_method + 2)
        };
        let mut routes = self
            .routes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // All three members of the triple route to the owner: the body,
        // the result render, and the admission projection (the dsh
        // `projectContent` twin served by the connection's projection
        // leg).
        let owner = (server.to_owned(), session.map(str::to_owned));
        routes.insert(execute_method, owner.clone());
        routes.insert(render_method, owner.clone());
        routes.insert(project_method, owner);
        drop(routes);
        Ok(AllocatedRoute {
            execute_method,
            render_method,
            project_method,
        })
    }

    /// Withdraws one server: removes the name and releases its routing
    /// ownership (the methods stop routing, but their numbers are never
    /// reissued — the private `next_method` counter is monotonic),
    /// detaching the shared tools when the realm empties (the dsh
    /// last-disposer semantics).
    pub fn unregister(&self, realm: RealmKey, server: &str) {
        self.unregister_scoped(realm, None, server);
    }

    /// Withdraws one scoped server (the M3 ACP runtime mounts).
    pub fn unregister_scoped(&self, realm: RealmKey, session: Option<&str>, server: &str) {
        let scope = (realm, session.map(str::to_owned));
        let mut servers = self
            .servers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(names) = servers.get_mut(&scope) else {
            return;
        };
        if !names.remove(server) {
            return;
        }
        let owner = (server.to_owned(), session.map(str::to_owned));
        self.routes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|_, route| route != &owner);
        if names.is_empty() {
            servers.remove(&scope);
        }
        let all_empty = servers.is_empty();
        drop(servers);
        if all_empty {
            self.detach_tools();
        }
    }

    /// The owner of one tool-routing method, when live.
    #[must_use]
    pub fn route_owner(&self, method: u32) -> Option<String> {
        self.route_owner_scoped(method).map(|(server, _)| server)
    }

    /// Drops one name reservation a failed shared-tool attachment left
    /// behind (the rollback leg of [`Self::register_scoped`]); the route
    /// triple has not been allocated yet, so only the name is withdrawn.
    fn withdraw_reservation(&self, scope: &(RealmKey, Option<String>), server: &str) {
        let mut servers = self
            .servers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(names) = servers.get_mut(scope) else {
            return;
        };
        names.remove(server);
        if names.is_empty() {
            servers.remove(scope);
        }
    }

    /// The owner server and its session scope of one tool-routing method.
    #[must_use]
    pub fn route_owner_scoped(&self, method: u32) -> Option<RouteOwner> {
        self.routes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&method)
            .cloned()
    }

    /// Whether one server is announced in one realm.
    #[must_use]
    pub fn has_server(&self, realm: RealmKey, server: &str) -> bool {
        self.has_server_scoped(realm, None, server)
    }

    /// Whether one server is announced in one (realm, session) scope.
    #[must_use]
    pub fn has_server_scoped(&self, realm: RealmKey, session: Option<&str>, server: &str) -> bool {
        self.owner_scope(realm, session, server).is_some()
    }

    /// The scope that owns one server for a caller scope, when visible.
    ///
    /// The session layer shadows the global one (the dsh
    /// `ScopedLayers.merge` precedence: the nearest layer wins a name), so
    /// a session-scoped mount answers for its own namespace before the
    /// shared global registration does.
    ///
    /// Routing frames carry this owner scope rather than the caller's
    /// session: a session calling a globally configured server must reach
    /// the global connection, whose owner scope is `None` (the static
    /// connection shell ignores every session-framed request, and the
    /// runtime mount manager owns only frames naming one of its sessions).
    #[must_use]
    pub fn owner_scope(
        &self,
        realm: RealmKey,
        session: Option<&str>,
        server: &str,
    ) -> Option<RouteOwner> {
        let servers = self
            .servers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let scoped = session
            .and_then(|session| servers.get(&(realm, Some(session.to_owned()))))
            .is_some_and(|names| names.contains(server));
        if scoped {
            return Some((server.to_owned(), session.map(str::to_owned)));
        }
        servers
            .get(&(realm, None))
            .is_some_and(|names| names.contains(server))
            .then(|| (server.to_owned(), None))
    }

    /// The sorted server names of one realm (the section text source).
    #[must_use]
    pub fn servers_of(&self, realm: RealmKey) -> Vec<String> {
        self.servers_of_scoped(realm, None)
    }

    /// The sorted server names visible to one session scope: the global
    /// names plus that session's own names.
    #[must_use]
    pub fn servers_of_scoped(&self, realm: RealmKey, session: Option<&str>) -> Vec<String> {
        let names: BTreeSet<String> = {
            let servers = self
                .servers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut names = BTreeSet::new();
            if let Some(global) = servers.get(&(realm, None)) {
                names.extend(global.iter().cloned());
            }
            if let Some(session) = session
                && let Some(scoped) = servers.get(&(realm, Some(session.to_owned())))
            {
                names.extend(scoped.iter().cloned());
            }
            drop(servers);
            names
        };
        names.into_iter().collect()
    }

    /// Serves one resource tool body call (`{"call": WireExecution}`),
    /// routing the operation to the owning connection.
    ///
    /// The reply is the `WireBodyReply` union the fr-tools body face
    /// decodes: `{"value": ...}` or `{"error": {"message": ...}}`.
    ///
    /// The routing frame carries the **owner scope** rather than the
    /// caller's session: a session calling a globally configured server
    /// must reach the global connection (see [`Self::owner_scope`]).
    #[must_use]
    pub fn request(&self, call: &Value) -> Value {
        let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
        let server = arguments
            .get("server")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let session = call.get("agent").and_then(Value::as_str);
        let Some((server, owner_session)) = self.owner_scope(GLOBAL_REALM, session, &server) else {
            return body_error(&unavailable_server_error(&server));
        };
        let Some(op) = operation_of(call.get("name").and_then(Value::as_str), &arguments) else {
            return body_error("mcp-resources: unknown resource operation");
        };
        let payload = serde_json::to_vec(&json!({
            "server": server,
            "op": op,
            "session": owner_session,
        }))
        .unwrap_or_default();
        let raw = self.dispatcher.round_trip(&payload, false);
        // An untouched chain (identity continuation) means no connection
        // answered despite the registry — fail closed.
        if raw == payload {
            return body_error(&format!(
                "mcp-resources: no connection answered for server \"{server}\""
            ));
        }
        match serde_json::from_slice::<ReplyEnvelope>(&raw) {
            Ok(ReplyEnvelope {
                ok: true,
                value: Some(value),
                ..
            }) => json!({ "value": value }),
            // Any arm carrying an error text wins over the ok flag: the
            // connection projects failures as `ok: false`, and a success
            // envelope never populates `error`.
            Ok(ReplyEnvelope {
                error: Some(error), ..
            }) => body_error(&error),
            Ok(_) => body_error("mcp-resources: malformed routing reply"),
            Err(_) => body_error("mcp-resources: undecodable routing reply"),
        }
    }

    /// Serves one dynamically routed tool body, render, or projection
    /// call: the method locates the owning server, the waterfall event
    /// carries the frame, and the owner's final bytes pass through
    /// verbatim (the untouched identity continuation fails closed).
    ///
    /// The method is a caller-supplied selector on a `pub` face: a value
    /// below [`crate::wire::METHOD_TOOL_ROUTE_BASE`] cannot name a route
    /// and is refused inside the lookup rather than underflowing.
    #[must_use]
    pub fn route_tool(&self, method: u32, frame: &Value) -> Value {
        // A method below the route base cannot name any allocated route:
        // that is an out-of-vocabulary method, not "no owner". The two
        // refusals are distinct so an operator can tell a caller bug
        // (unknown method) from a withdrawn connection (unallocated one).
        if method < crate::wire::METHOD_TOOL_ROUTE_BASE {
            return body_error("mcp-resources: the method names no tool route");
        }
        let Some((server, owner_session)) = self.route_owner_scoped(method) else {
            return body_error(&format!(
                "mcp-resources: no connection owns tool route {method} (unknown or unallocated method)"
            ));
        };
        let Some(offset) = method.checked_sub(crate::wire::METHOD_TOOL_ROUTE_BASE) else {
            return body_error("mcp-resources: the method names no tool route");
        };
        let kind = match offset % 3 {
            0 => McpRouteKind::Execute,
            1 => McpRouteKind::Render,
            _ => McpRouteKind::ProjectContent,
        };
        let payload = serde_json::to_vec(&json!({
            "server": server,
            "kind": kind.label(),
            "frame": frame,
            "session": owner_session,
        }))
        .unwrap_or_default();
        let raw = self.dispatcher.round_trip(&payload, true);
        if raw == payload || raw.is_empty() {
            return body_error(&format!(
                "mcp-resources: no connection answered for server \"{server}\""
            ));
        }
        serde_json::from_slice::<Value>(&raw)
            .unwrap_or_else(|_| body_error("mcp-resources: undecodable tool route reply"))
    }

    /// Renders one tool result (`{"args", "value"}`) into the verbatim
    /// attributed text block (the dsh `renderResourceResult` twin).
    #[must_use]
    pub fn render(&self, frame: &Value) -> Value {
        let server = frame
            .get("args")
            .and_then(|args| args.get("server"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let value = frame.get("value").cloned().unwrap_or(Value::Null);
        let rendered = render_blob_guarded(&value);
        let block = ContentBlock::Known(KnownContentBlock::Text {
            text: format!("MCP server: {server}\n{rendered}"),
        });
        serde_json::to_value(vec![block]).unwrap_or_else(
            |_| json!([{ "type": "text", "text": format!("MCP server: {server}") }]),
        )
    }

    /// The `mcp-resource-servers` section text for one realm.
    #[must_use]
    pub fn section_text(&self, realm: RealmKey) -> String {
        wire::resource_servers_section(&self.servers_of(realm))
    }

    /// The `mcp-resource-servers` section text for one assembling session:
    /// its own runtime mounts plus the shared global servers.
    #[must_use]
    pub fn section_text_scoped(&self, realm: RealmKey, session: Option<&str>) -> String {
        wire::resource_servers_section(&self.servers_of_scoped(realm, session))
    }

    /// Stops the dispatcher worker (teardown, before the vtable dies).
    pub fn shutdown(&self) {
        self.dispatcher.stop();
    }

    /// Attaches the three shared tools (the first-server effect).
    fn attach_tools(&self) -> Result<(), String> {
        let mut live = self
            .tools_live
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *live {
            return Ok(());
        }
        let registrations = wire::tool_registrations();
        for (attached, registration) in registrations.iter().enumerate() {
            if let Err(error) = self.seams.register_tool(registration) {
                for previous in registrations.iter().take(attached) {
                    let name = previous
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let () = self.seams.unregister_tool(name).unwrap_or(());
                }
                return Err(error);
            }
        }
        *live = true;
        drop(live);
        Ok(())
    }

    /// Detaches the three shared tools (the last-disposer effect).
    fn detach_tools(&self) {
        let mut live = self
            .tools_live
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !*live {
            return;
        }
        for registration in wire::tool_registrations() {
            let name = registration
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let () = self.seams.unregister_tool(name).unwrap_or(());
        }
        *live = false;
    }
}

/// Maps one tool name and its arguments to the routed operation
/// document (the dsh `McpResourceRequest` union).
fn operation_of(tool: Option<&str>, arguments: &Value) -> Option<Value> {
    let mut op = match tool {
        Some("list_mcp_resources") => json!({ "method": "resources/list" }),
        Some("list_mcp_resource_templates") => json!({ "method": "resources/templates/list" }),
        Some("read_mcp_resource") => json!({
            "method": "resources/read",
            "uri": arguments.get("uri").and_then(Value::as_str).unwrap_or_default(),
        }),
        _ => return None,
    };
    if let Some(cursor) = arguments.get("cursor").and_then(Value::as_str) {
        op["cursor"] = Value::String(cursor.to_owned());
    }
    Some(op)
}

/// Builds the `{"error": {"message": ...}}` body reply.
fn body_error(message: &str) -> Value {
    fr_wire::mcp::body_error(message)
}

/// Serializes one value with every string member keyed `blob` replaced
/// by the verbatim programmatic-caller notice (the dsh
/// `renderResourceResult` JSON.stringify replacer twin).
fn render_blob_guarded(value: &Value) -> String {
    fn walk(value: &Value) -> Value {
        match value {
            Value::Object(map) => Value::Object(
                map.iter()
                    .map(|(key, item)| {
                        let replaced = if key == "blob" && item.is_string() {
                            Value::String(format!(
                                "[binary resource: {} base64 characters; available to programmatic callers]",
                                item.as_str().map_or(0, str::len)
                            ))
                        } else {
                            walk(item)
                        };
                        (key.clone(), replaced)
                    })
                    .collect(),
            ),
            Value::Array(items) => Value::Array(items.iter().map(walk).collect()),
            other => other.clone(),
        }
    }
    serde_json::to_string(&walk(value)).unwrap_or_else(|_| "null".to_owned())
}

#[cfg(test)]
mod tests;
