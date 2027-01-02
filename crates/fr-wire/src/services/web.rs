/// The `'webServer'` service face (owner crate `fr-web`, appendix v3 §9.1).
///
/// B-case layering: `fr-web` owns the HTTP/RFC6455 carrier and the static
/// asset surface; `fr-web-connection` lazily injects it at activation
/// time (no descriptor static inject edge — the W0 assembly probe pins
/// the cycle-free wiring).
pub mod web_server {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "webServer";
    /// Face metadata echo (`{plugin, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// Register one named route (`{kind, path, handler, bodyMode?}`).
    pub const METHOD_REGISTER_ROUTE: u32 = 12;
    /// Register one exact-path upgrade route (`{path, handler}`).
    pub const METHOD_REGISTER_UPGRADE: u32 = 13;
    /// Claim the fallback seat (`Endpoint`).
    pub const METHOD_CLAIM_FALLBACK: u32 = 14;
    /// Release the fallback seat.
    pub const METHOD_RELEASE_FALLBACK: u32 = 15;
    /// Append one index-injection contributor (`Endpoint`).
    pub const METHOD_ADD_CONTRIBUTOR: u32 = 16;
    /// Append one raw index tap (`Endpoint`).
    pub const METHOD_ADD_TAP: u32 = 17;
    /// Render one index body (the structured rows and taps).
    pub const METHOD_RENDER_INDEX: u32 = 18;
    /// The read-only route-table snapshot.
    ///
    /// `{}` → `{exact: [path...], prefixes: [path...], upgrades: [path...]}`;
    /// the W2-a assembly probe reads it to prove the gateway's `/api` seat is
    /// registered on the live table.
    pub const METHOD_ROUTE_SNAPSHOT: u32 = 19;
    /// Finalizes the web-api attachment once every involved activation has
    /// committed.
    ///
    /// Called by the host after the entry's adopt facts return, never from
    /// inside adopt itself (D31's inactive-granter prohibition).
    pub const METHOD_API_ATTACH: u32 = 21;
    /// Publishes a runtime-ready announcement held until API registration completes.
    pub const METHOD_PUBLISH_READY: u32 = 22;
    /// Removes one named route (`{kind, path}` → `{unregistered: bool}`).
    ///
    /// The fr carrier face for a route owner's effect disposer (the dsh
    /// `webServer.register` returned disposer): the route table already
    /// supports removal, this exposes it across the dynamic channel.
    pub const METHOD_UNREGISTER_ROUTE: u32 = 23;
    /// `{rpcId}` → `{cancelled: bool}` — whether the carrier recorded a
    /// cancellation for one in-flight RPC call (the HTTP client aborted the
    /// request and announced it on `/api/rpc-cancel`).
    ///
    /// A consumer polls this from its own call loop (the aggregate adapter's
    /// `rpc-call` holds its activation lock for the call, so the cancellation
    /// cannot ride a re-entrant `webApi` call): the carrier owns the registry
    /// and its mutex is free while the call runs.
    pub const METHOD_CALL_CANCELLED: u32 = 24;
    /// The `/api` path the Web transport posts an aborted RPC's `{rpcId}` to.
    ///
    /// The carrier's client-disconnect cancellation face: the browser's
    /// `AbortSignal` announces itself here because a synchronous host call
    /// cannot observe the closed socket.
    pub const RPC_CANCEL_PATH: &str = "/api/rpc-cancel";
}

/// The `'webApp'` service face (owner crate `fr-web`, appendix v3 §9.1).
pub mod web_app {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "webApp";
    /// Face metadata echo (`{plugin, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
}

/// The `'connection'` service face (owner crate `fr-web-connection`, §9.1).
///
/// One direction only: the carrier (`fr-web`) calls these on each request;
/// `connection` never calls back into `fr-web` inside a request (a dylib
/// instance call is closed to re-entry, `reentrancy_cycle`).
pub mod connection {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "connection";
    /// Face metadata echo (`{plugin, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// `{headers, method, path, query, token?, nowMillis}` → the admit verdict:
    /// `{status: 403|401}` or `{peer: {id, principal, interactions, ...}}`.
    pub const METHOD_ADMIT: u32 = 1;
    /// The same request shape → the index outcome: `{"serve": true}` or a
    /// response `{status, headers, body(base64)}` (a `303` mint, a `401`).
    pub const METHOD_AUTHORIZE_INDEX: u32 = 2;
    /// The same request shape → the `/connect` response
    /// `{status, headers, body(base64)}` (`302` + API cookie, `400`, `401`).
    pub const METHOD_AUTHORIZE_CONNECT: u32 = 3;
    /// The upgrade request shape → the socket admission:
    /// `{browser: <peer>}` | `{peer, releaseId}` | `{status: 401|403|409}`.
    pub const METHOD_ADMIT_SOCKET: u32 = 4;
    /// `{peerId}` → `{}` — release one API mux socket (idempotent).
    pub const METHOD_RELEASE_SOCKET: u32 = 5;
    /// `{}` → `{maxRequestBodyBytes, scheme, authenticatedUrlBase?}` — the
    /// carrier reads the bridge cap and the listener scheme once per request.
    pub const METHOD_LIMITS: u32 = 6;
}

/// The `'typertGateway'` service face (owner crate `fr-web-gateway`,
/// appendix v3 §9.1: mux/schema/events).
///
/// The carrier (`fr-web`) owns every socket, so the gateway never holds one:
/// the carrier hands it one text frame per call and the gateway answers the
/// downlink frames plus an optional close instruction (appendix v3 §6.1, the
/// W1-c contract decision). The generic route/upgrade registration and the
/// index-injection faces ride the `webServer` service, not this one.
pub mod typert_gateway {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "typertGateway";
    /// Face metadata echo (`{plugin, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// One text frame round trip: `{text, bytes}` → `{downlinks: [frame],
    /// close?: {code, reason}}`.
    pub const METHOD_MUX_FRAME: u32 = 1;
    /// Register one RPC endpoint descriptor the schema gate validates against
    /// (`{namespace, method, mode, parameters, resources?, cancellation?}`).
    pub const METHOD_REGISTER_ENDPOINT: u32 = 2;
    /// Register the forwarded-event back end the `$events` stream reads.
    pub const METHOD_REGISTER_EVENTS: u32 = 3;
    /// `{event, args, resources?}` → the emit downlinks (one per answering
    /// event stream).
    pub const METHOD_BROADCAST_EVENT: u32 = 4;
    /// `{clientId,eventId,outcome}` → `{}` — the `$events/result` unary face.
    pub const METHOD_EVENT_RESULT: u32 = 5;
    /// `{}` → `{live}` — whether an owner answering event stream is open.
    pub const METHOD_HAS_LIVE_CLIENT: u32 = 6;
    /// The Gateway-internal logical stream carrying forwarded events (verbatim
    /// dsh `REMOTE_EVENT_STREAM_ENDPOINT`).
    pub const EVENTS_ENDPOINT: &str = "$events";
    /// The carrier reports one mux socket's end.
    ///
    /// Payload `{streamIds: [...]}` names the `$events` streams that socket
    /// opened, so each generation closes and its pending waterfalls settle (a
    /// closed socket must never leave a generation or a pending waterfall
    /// behind).
    pub const METHOD_MUX_CLOSE: u32 = 7;
    /// `{}` → `{heartbeatIntervalMs, streamInboxBytes}` — the transport tuning
    /// the carrier arms its mux socket from (the gateway row's config).
    pub const METHOD_MUX_CONFIG: u32 = 8;
    /// One unary RPC dispatch on the `/api` prefix seat: the `RouteRequest`
    /// document in, one `RouteReply` out (appendix v3 §8.6).
    ///
    /// The gateway registers the `/api` prefix route itself (W2-a), so the
    /// carrier hands it every `/api` request no exact route claims; the shell
    /// answers the `{type:'server-response',rpcId,result}` projection.
    pub const METHOD_RPC_DISPATCH: u32 = 9;
    /// Drain the queued downlink frames of the caller's live streams.
    ///
    /// Request `{streamIds: [string]}` names every logical stream the one mux
    /// socket opened; reply `{downlinks: [string], closed: [string]}` answers
    /// the frames queued since the last poll in enqueue order and the ids the
    /// Host has terminated (their `end`/`error` frame was delivered). The
    /// carrier polls once per received frame and once per short tick while any
    /// of its streams is live, so a stream frame reaches the socket without a
    /// client uplink (appendix v3 §6.1; the cross-dylib push gap's carrier-pull
    /// resolution).
    pub const METHOD_MUX_POLL: u32 = 10;
    /// Start one scoped forwarded waterfall (the answerer bridge's non-blocking
    /// half; appendix v3 §6.1 `startRemoteEvent`).
    ///
    /// Request `{event, agentId, request}` → `{eventId, holders}`. The gateway
    /// records the pending event, queues its `waterfall` frame on every
    /// answering (owner) generation, and answers at once: it never waits for a
    /// client result inside the call (a dougong per-instance lock covers the
    /// whole foreign entry, so parking here would stall every other connection's
    /// poll and risk `reentrancy_cycle`). The caller polls
    /// [`METHOD_TAKE_SETTLED`] from inside its own call to collect the outcome.
    /// `holders` is the number of generations the frame was delivered to (zero
    /// when no owner generation is open — the waterfall then has no one to answer
    /// it).
    pub const METHOD_START_WATERFALL: u32 = 11;
    /// Drain the settled waterfalls (the answerer bridge's pull half).
    ///
    /// `{}` → `{settled: [{eventId, outcome}]}` drains every settlement recorded
    /// since the last call, in settlement order. The answerer bridge cannot be
    /// woken by a callback (a dougong per-instance lock is held across the whole
    /// answerer call, so an inbound callback to this instance would deadlock);
    /// it polls this selector from inside its own call instead, draining the
    /// queue the gateway filled when the browser submitted `$events/result`.
    pub const METHOD_TAKE_SETTLED: u32 = 12;
}

/// The `'webApi'` marker service face (owner crate `fr-web-api`,
/// appendix v3 §9.1: RPC adapter aggregate + exact routes).
///
/// W1-d adds the exact-route dispatch face the carrier reaches per `/api`
/// request, the chunk-pull face a large response body rides (the dougong 16 MiB
/// single-reply ceiling), the streaming request-body face a `streaming` route
/// receives chunk by chunk, and the body-cursor cancellation face. The RPC
/// method registry lands with W2.
pub mod web_api {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "webApi";
    /// Face metadata echo (`{plugin, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// One exact-route dispatch: the `RouteRequest` document in, one
    /// `RouteReply` out (whose `bodyStream` cursor a large body is pulled from).
    pub const METHOD_DISPATCH: u32 = 1;
    /// `{chunkId}` → `{data: base64, end}` — pull one response-body chunk.
    pub const METHOD_BODY_CHUNK: u32 = 2;
    /// `{chunkId}` → `{}` — release one response-body cursor (the carrier's
    /// write failed or the client went away).
    pub const METHOD_CANCEL_BODY: u32 = 3;
    /// One streaming request-body frame: `{route, seq, chunk: base64, end}` →
    /// `{ack, response?}` (a `streaming` route's handler face).
    pub const METHOD_BODY_FRAME: u32 = 4;
    /// Register the exact routes this artifact owns on the carrier's
    /// `webServer` (the attach handshake; `{}` → `{registered: n}`).
    pub const METHOD_REGISTER_ROUTES: u32 = 5;
    /// One aggregated unary RPC call (the W2-a dispatch bridge): the gateway
    /// hands `{endpoint, args, principal, rpcId}` and the aggregate adapter
    /// answers `{ok:true, value?, attachments?}` or `{ok:false, error}`.
    pub const METHOD_RPC_CALL: u32 = 6;
    /// One stream-endpoint open (the W2-c1 stream bridge).
    ///
    /// The gateway hands `{endpoint, args, principal, rpcId}` and the adapter
    /// answers `{frames:[Value], follow:{sessionId,nextSeq,includeAssistant}|null}`
    /// — the opening frames plus the live-tail subscription the gateway owns. A
    /// `follow` of `null` means the stream has no live tail (the gateway then
    /// queues `end`).
    pub const METHOD_STREAM_OPEN: u32 = 7;
    /// One access-resource read for a session-scoped method.
    ///
    /// The gateway hands `{args:[<args doc>]}` and the adapter answers
    /// `{resources:[<sessionId>]}` (the session the call reads), so a non-owner's
    /// access decision is judged against that session rather than `global`
    /// (appendix v3 §7's resources priority: the method's declared reader).
    pub const METHOD_SESSION_RESOURCE: u32 = 8;
    /// One attach-wait settle read (the W2-e attach-wait poll).
    ///
    /// The gateway hands `{agentId, callId}` and the adapter answers
    /// `{settled: bool}` — whether the foreground wait has closed (the
    /// stream then ends and the claim releases).
    pub const METHOD_WAIT_SETTLED: u32 = 9;
    /// One adapter-tail increment poll (the W4-a adapter-poll tail).
    ///
    /// The gateway hands `{streamId, cursor}` per mux-poll tick for every
    /// live `Subscription::Adapter` stream, and the adapter answers
    /// `{frames: [Value], cursor: u64, closed: bool}` — the frames queued
    /// since `cursor`, the new watermark, and whether the generation has
    /// ended (`closed: true` makes the gateway queue the terminal `end`).
    /// The frames are process-local generator output (a workspace feed's
    /// domain queue); a cross-dylib call cannot push, so the carrier's
    /// 16 ms poll is the delivery rhythm.
    pub const METHOD_STREAM_POLL: u32 = 10;
    /// One uplink deposit (the W4-c web terminal input face): the
    /// gateway folds a browser `item` frame addressed to one adapter
    /// stream and forwards `{streamId, item}` outside its lock.
    ///
    /// The adapter deposits the value onto the named stream's domain
    /// queue (`{}` on success); the stream's own poll drains it. An
    /// unknown stream answers the `Err` face (the budget overflow arm
    /// rides the same channel with its own diagnostic).
    pub const METHOD_UPLINK: u32 = 11;
    /// The path `/api/file` (the inline file/image read).
    pub const PATH_FILE: &str = "/api/file";
    /// The path `/api/session.export` (the session-log ZIP).
    pub const PATH_SESSION_EXPORT: &str = "/api/session.export";
    /// The path `/api/present.host` (the deliverables desktop metadata).
    pub const PATH_PRESENT_HOST: &str = "/api/present.host";
    /// The path `/api/present.open` (open a presented file).
    pub const PATH_PRESENT_OPEN: &str = "/api/present.open";
    /// The path `/api/changes.summary` (one announced change summary).
    pub const PATH_CHANGES_SUMMARY: &str = "/api/changes.summary";
    /// The path `/api/changes.open` (open a changed file).
    pub const PATH_CHANGES_OPEN: &str = "/api/changes.open";
    /// The path `/api/changes.diff` (one file's comparison).
    pub const PATH_CHANGES_DIFF: &str = "/api/changes.diff";
    /// The path `/api/session/uploadFileBinary` (the raw streaming upload
    /// route; the dsh `FILE_UPLOAD_PATH`, client/file-upload/src/protocol.ts).
    pub const PATH_SESSION_UPLOAD_BINARY: &str = "/api/session/uploadFileBinary";
    /// The response-body chunk ceiling (256 KiB; each `body-chunk` reply stays
    /// far below the 16 MiB single-reply cap).
    pub const BODY_CHUNK_BYTES: usize = 256 * 1024;
}

/// The `'remoteAccess'` service face (owner crate `fr-remote-access`,
/// appendix v3 §7). The action verb `remoteAccess/follow` is camelCase
/// verbatim (protocol wire exemption).
pub mod remote_access {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "remoteAccess";
    /// Face metadata echo (`{plugin, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// `{principal, action, resources, args?}` → `{allow}` or
    /// `{deny, reason}` — the gateway's `decide` face.
    pub const METHOD_DECIDE: u32 = 1;
    /// `{principal}` → the opening snapshot baseline frame.
    pub const METHOD_SNAPSHOT_FOR: u32 = 2;
    /// `{principal, action, resource}` → `{allow}` — the list-filter face.
    pub const METHOD_ALLOWS: u32 = 3;
    /// The always-allow follow action name (verbatim dsh wire word).
    pub const ACTION_FOLLOW: &str = "remoteAccess/follow";
    /// The index injection row key (`__FR_REMOTE_ACCESS__`).
    pub const SNAPSHOT_KEY: &str = "__FR_REMOTE_ACCESS__";
}

/// The `'settings'` service face (owner crate `fr-settings`, appendix v3
/// §8.4: describe/update/replace/mutate/openSettingsDocument).
pub mod settings {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "settings";
    /// Face metadata echo (`{plugin, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// The layer view of every assembly row: namespaces, schemas, values,
    /// revisions (`{}` → `{writable, hasDocument, namespaces:[...]}`).
    pub const METHOD_LIST_NAMESPACES: u32 = 1;
    /// Merge a patch into one namespace's stored user section
    /// (`{ns, patch, expectedRevision?}` → `{value}`).
    pub const METHOD_UPDATE: u32 = 2;
    /// Replace one namespace's user section wholesale
    /// (`{ns, section, expectedRevision?}` → `{value}`).
    pub const METHOD_REPLACE: u32 = 3;
    /// Apply path-addressed edits to one namespace's user section
    /// (`{ns, ops, expectedRevision?}` → `{value}`).
    pub const METHOD_MUTATE: u32 = 4;
    /// Materialize the settings document and hand it to the desktop opener
    /// (`{}` → `{opened:true}`).
    pub const METHOD_OPEN_DOCUMENT: u32 = 5;
    /// The forwarded bus event a successful write emits
    /// (`{ns, revision}`; dsh `settings/document-updated` verbatim).
    pub const EVENT_DOCUMENT_UPDATED: &str = "settings/document-updated";
    /// The live-apply bus event a successful write emits for the plugin's primary row.
    ///
    /// Payload (`{ns, name, value}`): the composed new row config, so a
    /// runtime-config consumer applies its volatile fields without a restart
    /// (fr-internal; not forwarded to the Web client).
    pub const EVENT_APPLIED: &str = "settings/applied";
    /// Wire error code: every write refusal that is not a stale revision
    /// (dsh verbatim).
    pub const CODE_REJECTED: &str = "settings/rejected";
    /// Wire error code: the stored revision moved after the caller read it
    /// (dsh verbatim).
    pub const CODE_CONFLICT: &str = "settings/conflict";
}

/// The `'workspace'` service face (owner crate `fr-workspace`,
/// appendix v3 §8.5: workspace CRUD/follow + workspaceFiles).
///
/// Method numbering is the artifact's own space starting past describe
/// (the settings/agentPresets per-service precedents).
pub mod workspace {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "workspace";
    /// Face metadata echo (`{plugin, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// Create or idempotently resolve one Workspace over an existing
    /// directory (`{path}` → `{workspace, created}`; the dsh `create`).
    pub const METHOD_CREATE: u32 = 1;
    /// Initialize or reuse the default Workspace during first-use
    /// startup (`{documentsDirectory?}` → `{workspace: view | null}`;
    /// the dsh `initializeDefault`, `null` = the ineligible arm).
    pub const METHOD_INITIALIZE_DEFAULT: u32 = 2;
    /// Rename one Workspace to a unique non-blank title
    /// (`{workspaceId, title}` → `{workspace}`; the dsh `rename`).
    pub const METHOD_RENAME: u32 = 3;
    /// Remove one Workspace registration (`{workspaceId}` →
    /// `{deleted: bool}`; the dsh `delete` domain arm — the Remote
    /// `not-found` mapping lives in the adapter).
    pub const METHOD_DELETE: u32 = 4;
    /// Move one Workspace within the registry display order
    /// (`{workspaceId, beforeWorkspaceId?}` → `{workspaceIds}`; the
    /// dsh `insertBefore`).
    pub const METHOD_INSERT_BEFORE: u32 = 5;
    /// Move one accounted Session within a Workspace
    /// (`{workspaceId, sessionId, beforeSessionId?}` → `{workspace}`).
    pub const METHOD_INSERT_SESSION_BEFORE: u32 = 6;
    /// Hide one known Session from grouping surfaces
    /// (`{sessionId}` → `{archivedSessionIds}`).
    pub const METHOD_ARCHIVE_SESSION: u32 = 7;
    /// Restore one archived Session (`{sessionId}` →
    /// `{archivedSessionIds}`).
    pub const METHOD_UNARCHIVE_SESSION: u32 = 8;
    /// Add one known unarchived Session to the pin set
    /// (`{sessionId}` → `{pinnedSessionIds}`).
    pub const METHOD_PIN_SESSION: u32 = 9;
    /// Drop one Session's pin (`{sessionId}` → `{pinnedSessionIds}`).
    pub const METHOD_UNPIN_SESSION: u32 = 10;
    /// The complete reconnect snapshot (`{}` → the baseline document;
    /// the dsh `feed.baseline`).
    pub const METHOD_BASELINE: u32 = 11;
    /// The follow increment poll (`{cursor: u64}` →
    /// `{frames: [Value], cursor: u64}` — the frames queued since the
    /// cursor and the new watermark; the adapter-poll tail's domain
    /// half).
    pub const METHOD_FOLLOW_POLL: u32 = 12;
    /// The follow queue's current watermark without draining (`{}` →
    /// `{watermark: u64}`; a new follow generation opens its cursor
    /// here so it never steals another live stream's pending frames).
    pub const METHOD_FOLLOW_WATERMARK: u32 = 13;
    /// Add one known Session to a Workspace's account (`{workspaceId,
    /// sessionId}` → `{workspace}`; the dsh `Workspace.attachSession`).
    ///
    /// The dsh face is an in-process object method (the session controller
    /// calls it directly after building a child), so it has no Remote row in
    /// the appendix §11.4 table; fr crosses a plugin boundary and therefore
    /// carries it explicitly. Idempotent: a session already in the account
    /// is not inserted twice.
    pub const METHOD_ATTACH_SESSION: u32 = 14;
    /// Removes one Session from a Workspace's account (`{workspaceId,
    /// sessionId}` → `{workspace}`; the dsh in-process `detachSession`).
    ///
    /// fr-own wire projection used by the webhook session-creation rollback;
    /// idempotent (an absent session leaves the record unchanged).
    pub const METHOD_DETACH_SESSION: u32 = 15;
    /// Resolve the Workspace accounting one Session (`{sessionId}` →
    /// `{workspace: view | null}`; the dsh `resolveBySession`).
    pub const METHOD_RESOLVE_BY_SESSION: u32 = 16;
    /// Read one saved environment (`{environmentId}` →
    /// `{environment: view | null}`; the dsh `environments.get`).
    pub const METHOD_ENVIRONMENT_GET: u32 = 17;
    /// Replace one saved environment's resource list (`{environmentId,
    /// resources}` → `{environment}`; the dsh `environments.setResources`).
    pub const METHOD_ENVIRONMENT_SET_RESOURCES: u32 = 18;
    /// Read which resources do not resolve to existing directories
    /// (`{resources}` → `{unavailable}`; the dsh `environments.unavailable`).
    pub const METHOD_ENVIRONMENT_UNAVAILABLE: u32 = 19;
    /// Archive every unarchived Session one Workspace accounts.
    ///
    /// `{workspaceId}` → `{archivedSessionIds, newlyArchivedSessionIds}` or
    /// `{workspace: null}` when the Workspace is unknown (the dsh 0.4
    /// `archiveAllSessions`).
    pub const METHOD_ARCHIVE_ALL_SESSIONS: u32 = 20;
    /// Reads only the archived Session id set (`{}` →
    /// `{archivedSessionIds}`).
    ///
    /// The dedicated read the subagent pre-step archive gate uses
    /// instead of the full baseline snapshot (the dsh in-process
    /// `archivedSessionIds` set).
    pub const METHOD_ARCHIVED_SESSION_IDS: u32 = 21;
}

/// The `'workspaceFiles'` service face (owner crate `fr-workspace`,
/// appendix v3 §8.5: read/readBytes/stat/list/changes).
///
/// The dsh shape is one Remote namespace over the shared filesystem;
/// fr carries it as a second provided service on the same artifact
/// (the descriptor's `provide` list), so the method space is this
/// artifact's 3000+ band (the fr-shell terminals precedent).
pub mod workspace_files {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "workspaceFiles";
    /// Face metadata echo (`{plugin, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 3000;
    /// Read one page of lines from a UTF-8 file (`{scope, path, range?}`
    /// → `{absolutePath, version, bytes?, offset, text, lines, eof}`;
    /// the dsh `read`).
    pub const METHOD_READ: u32 = 3001;
    /// Read a complete regular file or one byte window
    /// (`{scope, path, options?}` → `{absolutePath, version, bytes?,
    /// offset, data, eof}`; the dsh `readBytes`).
    pub const METHOD_READ_BYTES: u32 = 3002;
    /// One regular file's identity/size without its content
    /// (`{scope, path}` → `{absolutePath, version, bytes?}`).
    pub const METHOD_STAT: u32 = 3003;
    /// One workspace directory's direct children
    /// (`{scope, path}` → `{path, entries, truncated}`).
    pub const METHOD_LIST: u32 = 3004;
}
