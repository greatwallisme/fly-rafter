/// The `'mcp'` runtime mount face (owner crate `fr-mcp-mount`, the
/// 2026-11-10 Q11A user ruling): one single-instance plugin owns every
/// session's dynamic MCP connections for the ACP entry.
pub mod mcp {
    /// The provided service name consumers require.
    pub const SERVICE_NAME: &str = "mcp";
    /// Face metadata echo.
    pub const METHOD_DESCRIBE: u32 = 0;
    /// `{sessionId, servers: [ServerConfig...]}` → `{}` — validate and
    /// mount one session's runtime MCP servers (the dsh per-agent scope
    /// mounts; the config rows are the fr-mcp-core `ServerConfig` shape).
    pub const METHOD_MOUNT: u32 = 1;
    /// `{sessionId}` → `{}` — dispose every connection mounted for one
    /// session (tools, hub announcement, and instructions sections are
    /// withdrawn with it).
    pub const METHOD_UNMOUNT: u32 = 2;
}

/// The `'mcp-resources'` service face (owner crate `fr-mcp-resources`).
///
/// The scoped MCP resource hub (the dsh `mcp-resources` twin):
/// connection plugins announce their servers; the hub owns the three
/// shared resource tools and the `mcp-resource-servers` prompt section.
/// Resource requests route to the owning connection over the
/// `EVENT_RESOURCES_REQUEST` waterfall bus event (the multi-instance
/// routing judgment: same-artifact connection slots cannot offer
/// per-instance services in one realm, so ownership routing rides the
/// documented waterfall continuation instead of a callback service).
pub mod mcp_resources {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "mcp-resources";
    /// Face metadata echo (`{plugin, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// `{server}` -> `{registered: true}`; a live duplicate fails with
    /// the verbatim `mcp-client: serverName "X" is already in use...`
    /// (the dsh active-server-name reservation, hub-registry carried).
    pub const METHOD_REGISTER: u32 = 1;
    /// `{server}` -> `{}`; the disposal replicates the dsh
    /// active-server-name release.
    pub const METHOD_UNREGISTER: u32 = 2;
    /// The three resource tools' body endpoint: `{"call": WireExecution}`.
    ///
    /// Answered with the `WireBodyReply` union; unknown servers fail
    /// with the verbatim
    /// `MCP resource server "X" is unavailable in this agent's scope`.
    pub const METHOD_REQUEST: u32 = 3;
    /// The `mcp-resource-servers` section text provider (one
    /// `WireAssembleContext` in, one literal string out; the empty
    /// string when no server is visible in the assembling scope).
    pub const METHOD_SECTION_TEXT: u32 = 4;
    /// The three resource tools' render endpoint:
    /// `{"args": {"server": ...}, "value": ...}` -> `ContentBlock[]`
    /// carrying the verbatim `MCP server: <server>` attribution and the
    /// binary-blob replacement.
    pub const METHOD_RENDER: u32 = 5;
    /// `{sessionId?}` -> `{servers:[String]}`: the visible global and
    /// session-scoped server names, sorted (the read-only TUI list face).
    pub const METHOD_LIST_SERVERS: u32 = 6;
    /// The waterfall bus event carrying one resource request to the
    /// owning connection.
    ///
    /// Payload `{server, op, session}`: `session` is the owner scope the
    /// hub resolved (the session layer shadows the global registration, so
    /// a global owner frames `null`); the owner rewrites the chain value
    /// to the `{ok, value|error}` reply envelope while non-owners pass the
    /// payload through untouched.
    pub const EVENT_RESOURCES_REQUEST: &str = "mcp-resources/request";
    /// The waterfall bus event carrying one MCP tool body, render, or
    /// projection call to the owning connection.
    ///
    /// Payload `{server, kind, frame, session}`: `kind` is one
    /// [`McpRouteKind`](crate::services::McpRouteKind) label and `session` is the
    /// hub's allocated route owner (`null` for the global registration);
    /// the owner rewrites the chain value to the final `WireBodyReply` /
    /// `ContentBlock[]` bytes, non-owners pass the payload through
    /// untouched.
    pub const EVENT_TOOLS_ROUTE: &str = "mcp-tools/route";
    /// The first dynamically allocated tool-routing method (each
    /// registered server receives an execute/render/projection method
    /// triple from the hub; the fixed verbs stay below this base).
    pub const METHOD_TOOL_ROUTE_BASE: u32 = 100;
}

/// The `'mcpManager'` service face (owner crate `fr-mcp-manager`, dsh
/// `@deepseek-ai/dsh-mcp-manager`): the live fleet of managed MCP servers
/// from the manager row's `servers` config and plugin registrations.
pub mod mcp_manager {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "mcpManager";
    /// Shell metadata echo.
    pub const METHOD_DESCRIBE: u32 = 0;
    /// List the managed servers (`{}` → `{servers: [{name, configured,
    /// status}]}`).
    pub const METHOD_LIST: u32 = 1;
    /// Read one managed server's status (`{name}` → `{status}`).
    pub const METHOD_STATUS: u32 = 2;
    /// Rebuild one managed server from its current entry (`{name}` → `{}`).
    pub const METHOD_RESTART: u32 = 3;
    /// Probe one configured or registered server without touching its live
    /// instance (`{name}` → the probe result).
    pub const METHOD_PROBE: u32 = 4;
    /// Register one plugin-owned server (`{name, entry}` → `{}`).
    pub const METHOD_REGISTER: u32 = 5;
    /// Remove one plugin-owned server (`{name}` → `{}`).
    pub const METHOD_UNREGISTER: u32 = 6;
    /// The names still in their first connection attempt (`{}` or
    /// `{timeoutMs?}` → `{pending: [String]}`).
    ///
    /// With `timeoutMs` the provider parks until the list clears, the
    /// budget expires, or its activation stops (the dsh
    /// `whenSettled(signal)` native wait).
    pub const METHOD_WHEN_SETTLED: u32 = 7;
    /// Drop every registration owned by one activation (`{owner}`; the ABI
    /// v8 `watch` delivery target).
    pub const METHOD_RELEASE_BY_OWNER: u32 = 8;
    /// Open the management-surface list stream (`{}` →
    /// `{frames: [[...]], cursor, closed}`); the opening frame carries the
    /// complete `McpManagedServerView[]` list.
    pub const METHOD_WATCH_OPEN: u32 = 9;
    /// Poll the list stream since a cursor (`{cursor}` → `{frames, cursor,
    /// closed}`); a frame carries the complete list again only after a status
    /// or entry change, coalescing unread changes.
    pub const METHOD_WATCH_POLL: u32 = 10;
    /// The bus event one managed server's status changed
    /// (`{name, status}`).
    pub const EVENT_STATUS: &str = "mcp-manager/status";
}
