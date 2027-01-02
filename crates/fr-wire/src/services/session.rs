/// The `'session-projections'` service face.
///
/// Owner crate `fr-session-projections` since decision 51: the projection
/// registry split out of fr-session so fold calls never originate from
/// the persistence activation's held lane lock.
///
/// Q105′A/Q110′A′ history: the M1 faces once shared fr-session's export
/// table with `session-persistence`, which is why the selectors occupy the
/// 1000+ band; the split kept the numbering (wire-stable constants).
pub mod session_projections {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "session-projections";
    /// Register one projection unit (`{key, stateVersion, fold?, view?}`).
    ///
    /// Q110′A′: `fold` names the registrant's pure folding endpoint
    /// (full log to state, no outbound requires inside). `view` names the
    /// registrant's client-view endpoint (`{state}` → `{value}`); its
    /// absence declares a host-only unit that no delivery edge serves —
    /// the dsh `ProjectionDefinition.wire` absent arm, which `snapshot()`
    /// and `viewCheckpoint()` both skip outright.
    pub const METHOD_REGISTER: u32 = 1000;
    /// Read one unit's state (`{id, key}`) — the registry relay.
    pub const METHOD_STATE_OF: u32 = 1001;
    /// Pushes one registrant-held cell (`{id, key, state, seq}`; the 3A
    /// push-ruling face, per-session since REQ-FR-SESSION-23).
    ///
    /// A foldless registration pairs with updates here, and state-of
    /// answers the latest pushed cell with no fold relay (the
    /// prompt-assembly ring cut). The selector's 1004 value predates the
    /// decision-51 split (the shared artifact handed 1002-1003 to the
    /// persistence band) and stays for wire stability.
    pub const METHOD_UPDATE: u32 = 1004;
    /// Checkpoint every registered unit for one session
    /// (`{id}` → `{rows: {key: {ver, seq, val}}}`).
    ///
    /// Push units answer their current per-session cell; fold units
    /// materialize through their fold endpoint when no cell exists. The
    /// selector sits past the persistence band's ensure arm (1005).
    pub const METHOD_CHECKPOINT: u32 = 1006;
    /// Seed and advance projection cells from stored checkpoint rows
    /// (`{id, rows, header, inheritedEventCount, events}` →
    /// `{rows, asOfSeq}`).
    ///
    /// Fold units advance through their fold endpoint (the seed rides
    /// the payload); push units stay at the row's watermark and the
    /// registrant owns the tail replay (REQ-FR-SESSION-23).
    pub const METHOD_HYDRATE: u32 = 1007;
    /// View stored checkpoint rows as one version-filtered block
    /// (`{rows, keys?}` → `{values, asOfSeq}`).
    ///
    /// Only rows whose `ver` matches the live unit's stateVersion and
    /// whose unit declared a wire view are served (a viewless unit is
    /// host-only, the dsh `wire` absent arm); `asOfSeq` is the lowest
    /// served watermark (the listing hint face, REQ-FR-SESSION-23).
    pub const METHOD_VIEW: u32 = 1008;
    /// Release every projection registration owned by one activation
    /// (`{owner}`; the ABI v8 `watch` delivery target).
    ///
    /// Same numeric value as
    /// `session-persistence::METHOD_PERSISTED_REQUEST_HEADER` and
    /// `fs::METHOD_STREAM_TEXT`: dispatch is per service name (each
    /// service face routes only its own selectors), so the reuse is
    /// documented, not a conflict.
    pub const METHOD_RELEASE_BY_OWNER: u32 = 1009;
    /// Drop every cached projection cell for one deleted session
    /// (`{id}` → `{invalidated: bool}`; fr-own session-delete invalidation).
    pub const METHOD_INVALIDATE: u32 = 1010;
    /// The bus event one successful projection publish emits
    /// (`{sessionId, key, value, seq}`) — the dsh `sessionProjections.onChanged`
    /// broadcast this service had no face for until W2-c2.
    ///
    /// Payload `seq` is the cell's post-publish watermark (`observed_seq`). The
    /// event is a notification, never authority: a consumer re-reads the cell
    /// through `METHOD_STATE_OF`/`METHOD_CHECKPOINT`. Emitted only when the
    /// value actually changes (dsh's `!Object.is(prev, next)` gate).
    pub const EVENT_CHANGED: &str = "session-projection/changed";
}

/// The `'session-data'` service face (owner crate `fr-session-store`): the
/// State Map of registered Session states and the persisted data service
/// (dsh `ctx.sessionData`).
pub mod session_data {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "session-data";
    /// Shell metadata echo (`{}`).
    pub const METHOD_DESCRIBE: u32 = 2000;
    /// Read one registered state of a live session (`{id, key}`).
    pub const METHOD_GET_STATE: u32 = 2001;
    /// Read every selected registered state of a live session (`{id, keys?}`).
    pub const METHOD_GET_STATES: u32 = 2002;
    /// Checkpoint every registered state of a live session (`{id}` →
    /// `{rows: {key: {ver, seq, val}}}`).
    pub const METHOD_CHECKPOINT: u32 = 2003;
    /// Seed the State Map from stored rows over a log and return the
    /// refreshed rows (`{rows, header, inheritedEventCount, events}`).
    pub const METHOD_HYDRATE: u32 = 2004;
    /// Decode stored rows through the registration table (`{rows, keys?}`).
    pub const METHOD_DECODE_CHECKPOINT: u32 = 2005;
    /// Install stored rows as the starting cells of a live session's data
    /// (`{id, rows}`).
    pub const METHOD_RESTORE_CHECKPOINT: u32 = 2006;
    /// Mirror one registrant-pushed state into the State Map
    /// (`{id, key, state, seq, stateVersion}`).
    pub const METHOD_UPDATE_STATE: u32 = 2007;
    /// Drop every State Map cell for one session (`{id}`).
    pub const METHOD_INVALIDATE: u32 = 2008;
    /// Mark the service instance expired (`{}`).
    pub const METHOD_EXPIRE: u32 = 2009;
}

/// The `'session-folds'` service face (owner crate `fr-session-folds`).
///
/// Pure projection fold/view endpoints shared by the agent-loop and
/// subagent projection registrations. The relay's fold/view calls run
/// under the `session-projections` activation lock; hosting these pure
/// endpoints in the stateful `agent`/`subagents` activations let a
/// checkpoint fold wait on a lifecycle lock held across a thread join
/// (realm teardown), which deadlocked the cross-instance wait graph. A
/// dedicated zero-outbound activation gives the relay a lock that is
/// never held across a require or a join.
pub mod session_folds {
    /// The provided service name the relay resolves.
    pub const SERVICE_NAME: &str = "session-folds";
    /// Shell metadata echo (`{}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// `turnBoundary` fold (`{header, inheritedEventCount, events, seed, fromSeq}`).
    pub const METHOD_AGENT_TURN_BOUNDARY_FOLD: u32 = 1;
    /// `inbox` fold (the same request envelope).
    pub const METHOD_AGENT_INBOX_FOLD: u32 = 2;
    /// `modelSelection` fold (the same request envelope).
    pub const METHOD_AGENT_MODEL_SELECTION_FOLD: u32 = 3;
    /// `inbox` wire view (`{state}` → `{value}`).
    pub const METHOD_AGENT_INBOX_VIEW: u32 = 4;
    /// `modelSelection` wire view (`{state}` → `{value}`).
    pub const METHOD_AGENT_MODEL_SELECTION_VIEW: u32 = 5;
    /// `systemSections` fold (the same request envelope).
    pub const METHOD_AGENT_SYSTEM_SECTIONS_FOLD: u32 = 6;
    /// `subagentCatalog` fold.
    pub const METHOD_SUBAGENT_CATALOG_FOLD: u32 = 10;
    /// `subagentTiming` fold.
    pub const METHOD_SUBAGENT_TIMING_FOLD: u32 = 11;
    /// `subagent` identity fold.
    pub const METHOD_SUBAGENT_IDENTITY_FOLD: u32 = 12;
    /// `agentPreset` fold.
    pub const METHOD_SUBAGENT_AGENT_PRESET_FOLD: u32 = 13;
    /// `subagentCatalog` wire view.
    pub const METHOD_SUBAGENT_CATALOG_VIEW: u32 = 20;
    /// `subagentTiming` wire view.
    pub const METHOD_SUBAGENT_TIMING_VIEW: u32 = 21;
    /// `subagent` identity wire view.
    pub const METHOD_SUBAGENT_IDENTITY_VIEW: u32 = 22;
    /// `agentPreset` wire view.
    pub const METHOD_SUBAGENT_AGENT_PRESET_VIEW: u32 = 23;
}

/// The `'session-title'` service face (owner crate `fr-session-title`;
/// the dsh `ctx.sessionTitle` seam, kebab per the fr-wire judgment —
/// PRD 4.4 roster name realized by REQ-FR-SESSION-24, decision 50).
///
/// Four dsh service methods (get/rename/refresh/register) plus the two
/// projection fold endpoints the registration carries (`title` v1 and
/// `titleInput` v3, the dsh projection keys verbatim). The selectors sit
/// in the 1700+ band: free of the tool, fs, session-query, skills,
/// user-questions, goals and projections bands of the shared artifacts.
pub mod session_title {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "session-title";
    /// Shell metadata echo (`{}`).
    pub const METHOD_DESCRIBE: u32 = 1700;
    /// Register the sole title provider (`{id, automatic, endpoint}`
    /// → `{}`; the dsh `sessionTitle.register`, the answerer
    /// endpoint-reference precedent).
    pub const METHOD_REGISTER: u32 = 1701;
    /// Read the latest folded title snapshot (`{id}` → `{snapshot}` or
    /// `{}`; the dsh `sessionTitle.get`).
    pub const METHOD_GET: u32 = 1702;
    /// Accept an explicit user title (`{id, title}` → `{snapshot}`; the
    /// dsh `sessionTitle.rename`; empty-normalized input refuses with
    /// the title-invalid diagnostic).
    pub const METHOD_RENAME: u32 = 1703;
    /// Retry the provider or re-derive the fallback over a user pin
    /// (`{id}` → `{snapshot}` or `{}`; the dsh `sessionTitle.refresh`).
    pub const METHOD_REFRESH: u32 = 1704;
    /// The `title` projection's pure folding endpoint — the full log
    /// (`{header, inheritedEventCount, events}`) to `{state: string|null}`
    /// (Q110′A′; the dsh client view shape).
    pub const METHOD_FOLD_TITLE: u32 = 1705;
    /// The `titleInput` projection's pure folding endpoint — the full
    /// log to `{state: {first, count, lastSeq}|null}` (the bounded
    /// aggregate).
    pub const METHOD_FOLD_TITLE_INPUT: u32 = 1706;
    /// The `title` projection's wire view (`{state}` → `{value}`; dsh
    /// `view: state => state`).
    ///
    /// `titleInput` declares no wire at all in dsh (it is the title
    /// provider's own bookkeeping), so it registers without a view and no
    /// delivery edge serves it.
    pub const METHOD_VIEW_TITLE: u32 = 1707;
}

/// The `'time-context'` service face (owner crate `fr-time-context`).
///
/// The dsh `@deepseek-ai/dsh-time-context` twin: an opt-in request clock
/// that appends a durable, source-attributed reading to eligible steps.
/// The dsh package exposes no cross-plugin service — its whole surface is
/// the `agent/pre-step` listener plus the `timeContext` projection — so
/// this face carries only the describe echo and the fold endpoint the
/// relay needs for cold reads.
pub mod time_context {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "time-context";
    /// Face metadata echo (`{name, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// The relay's fold selector for the `timeContext` projection
    /// (dsh `stateVersion: 2`): `{header, inheritedEventCount, events}`
    /// → `{state}`.
    pub const METHOD_FOLD: u32 = 1800;
    /// Canonicalize one caller-supplied client zone (the dsh
    /// `canonicalClientTimeZone` rule over the owner's CLDR table and
    /// tzdb): `{value}` → `{zone?}` (absent when unusable).
    pub const METHOD_CANONICALIZE_ZONE: u32 = 1801;
    /// Sample the current process zone and canonicalize it (the dsh
    /// omitted-`timeZone` arm): `{}` → `{zone?}` (absent when the
    /// process zone has no IANA identity).
    pub const METHOD_PROCESS_ZONE: u32 = 1802;
}

/// The `'session-stats'` service face (owner crate `fr-session-stats`).
///
/// The dsh `@deepseek-ai/dsh-session-stats` twin: the plugin registers the
/// `sessionStats` projection unit (stateVersion 1) with the relay and serves
/// its fold/view endpoints; it provides no cross-plugin service beyond those
/// relay selectors. The method band is 1900+ (the disjoint method-space
/// judgment: the session-title 1700+ and time-context 1800 bands precede it,
/// the shell 2000+ bands follow).
pub mod session_stats {
    /// The provided service name the relay's registration names.
    pub const SERVICE_NAME: &str = "session-stats";
    /// Face metadata echo (`{name, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 1900;
    /// The `sessionStats` unit's pure folding endpoint — the full log
    /// (`{header, inheritedEventCount, events, seed?, fromSeq?}`) to
    /// `{state}` (the dsh `stateVersion: 1`, Q110′A′).
    pub const METHOD_FOLD: u32 = 1901;
    /// `{state}` → `{value}`: the `sessionStats` unit's wire view (the
    /// eight published totals; the dsh `wire.view`).
    pub const METHOD_VIEW: u32 = 1902;
}

/// The `'permission-presets'` service face (owner crate
/// `fr-permission-presets`).
pub mod permission_presets {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "permission-presets";
    /// Shell metadata echo.
    pub const METHOD_DESCRIBE: u32 = 0;
    /// The process-level preset catalog (dsh `catalog` remote).
    pub const METHOD_CATALOG: u32 = 1;
    /// The `permissions` projection's pure folding endpoint — the full
    /// log (`{header, inheritedEventCount, events}`) to `{state}` (Q110′A′).
    pub const METHOD_FOLD: u32 = 2;
    /// The `/permission` command's behavior face (`{agent, rawInput}`) —
    /// the leg the Phase 18 command registry calls.
    pub const METHOD_COMMAND: u32 = 3;
    /// The `permissions` projection's wire view (`{state}` → `{value:
    /// {currentValue}}`).
    ///
    /// dsh `view: state => ({ currentValue: this.derive(state) })`: the
    /// derived name needs this plugin's preset table plus the live sandbox
    /// mode, which is exactly why the view executes on the owner side.
    pub const METHOD_VIEW: u32 = 4;
    /// Resolves one preset's knob bundle (`{name}` → the dsh `PresetSpec`
    /// `{sandbox, approval, name?, description?}`; the dsh in-process
    /// `permissionPresets.resolve`).
    ///
    /// fr-own wire projection added for the webhook runtime's preflight;
    /// unknown names refuse with the domain's verbatim message.
    pub const METHOD_RESOLVE: u32 = 5;
    /// Applies one preset through its durable identity and plain knob writes
    /// (`{session, name}` → `{}`; the dsh in-process `permissionPresets.set`,
    /// no approval notice).
    pub const METHOD_SET: u32 = 6;
}

/// The `'sandbox-policy'` service face (owner crate `fr-sandbox`).
///
/// Batch 2b owner correction: batch 2a shipped a consumed subset with a
/// speculative `0 = declare-event-types` reservation, but the owner face
/// follows the approval precedent (a policy seam declares its own events
/// through `'session-persistence'`, it does not accept declarations), so
/// `describe` owns selector 0.
pub mod sandbox_policy {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "sandbox-policy";
    /// Shell metadata echo.
    pub const METHOD_DESCRIBE: u32 = 0;
    /// Read the deployment's default sandbox mode (`{}` → `{mode}`) — the
    /// capability fact dsh exposes as `ctx.shell.sandboxMode`.
    pub const METHOD_SANDBOX_MODE: u32 = 1;
    /// Resolve one capability call's complete policy
    /// (`{session?, mode?}` → `{mode, workspace_root, session_id?}`).
    pub const METHOD_RESOLVE: u32 = 2;
    /// The `sandbox:policy` runtime-context endpoint (`{agent?}` →
    /// `{text}`; the approval `context-text` precedent).
    pub const METHOD_CONTEXT_TEXT: u32 = 3;
    /// The `sandboxMode` projection's pure folding endpoint — the full log
    /// (`{header, inheritedEventCount, events}`) to `{state}` (Q110′A′).
    pub const METHOD_FOLD: u32 = 4;
    /// Register one runtime-only writable directory for a Session
    /// (`{session, directory}` → `{token}`; the dsh
    /// `sandboxPolicy.registerWritableRoot`).
    pub const METHOD_REGISTER_WRITABLE_ROOT: u32 = 5;
    /// Release one writable-root registration (`{token}` → `{removed}`);
    /// the dsh registration disposer.
    pub const METHOD_UNREGISTER_WRITABLE_ROOT: u32 = 6;
}

/// The `'sandbox'` process-confinement seam face (owner crate `fr-sandbox`).
///
/// Batch 2b band judgment: this service rides the same export table as
/// `sandbox-policy`, so its selectors occupy the 1000+ band (the
/// `session-projections` precedent — the dynamic channel hands a plugin
/// only the method selector).
pub mod sandbox {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "sandbox";
    /// Shell metadata echo.
    pub const METHOD_DESCRIBE: u32 = 1000;
    /// Wrap one exact argv confined under a per-call policy
    /// (`{argv, policy}` → the `ConfinedArgv` wire shape) or fail closed
    /// with `sandbox-unavailable`.
    pub const METHOD_CONFINE: u32 = 1001;
}

/// The `'subprocess'` service face (owner crate `fr-shell`).
///
/// 16a band judgment: three services ride one export table, so every
/// method number stays unique across the whole artifact (the
/// `session-projections`/`sandbox` 1000+ precedent) — `subprocess`
/// keeps the low band, `jobs` and `shell` occupy the 1000+ / 2000+
/// bands.
pub mod subprocess {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "subprocess";
    /// Shell metadata echo.
    pub const METHOD_DESCRIBE: u32 = 0;
    /// Spawn one fully-specified subprocess (collect/pipe/inherit
    /// per-stream stdio) and return its handle id.
    pub const METHOD_SPAWN: u32 = 1;
    /// Read one collected stream from a byte offset without consuming.
    pub const METHOD_READ: u32 = 2;
    /// Settle one handle's exit facts (managed-range wait, bounded).
    pub const METHOD_WAIT: u32 = 3;
    /// Begin the managed-range termination procedure (idempotent).
    pub const METHOD_TERMINATE: u32 = 4;
    /// Resolve a bare PATH name or absolute path to an executable.
    pub const METHOD_RESOLVE_EXECUTABLE: u32 = 5;
    /// `{handle, data}` → `{}` — write one UTF-8 chunk to the streamed
    /// stdin pipe (the M3 ACP bridge's line protocol).
    ///
    /// The spawn must have used the `{"stream": true}` stdin disposition;
    /// a handle without a streamed stdin refuses.
    pub const METHOD_WRITE: u32 = 6;
    /// `{handle}` → `{}` — close the streamed stdin pipe (EOF) without
    /// terminating the child (the dsh `child.stdin?.end()` dispose step).
    /// A handle without a streamed stdin is a no-op.
    pub const METHOD_CLOSE_STDIN: u32 = 7;
    /// `{handle, stream, from, timeout_ms, max_bytes?, wait_from?}` →
    /// `{read, sealed}` — one bounded read slice.
    ///
    /// Parks until the stream grows past `wait_from` (default `from`) or the
    /// collector seals (process exit), then answers up to `max_bytes` raw
    /// bytes read from `from` and the sealed flag. `max_bytes` caps one
    /// reply under the host ceiling; `read.next_offset` is the raw offset
    /// resumed after the returned slice (the whole-stream total without the
    /// cap). `wait_from > from` lets a caller re-read a trailing partial
    /// record without busy-looping. This is the M3 ACP client's line pump
    /// (no polling).
    pub const METHOD_WAIT_OUTPUT: u32 = 8;
    /// `{handle}` → `{}` — retires one settled handle row.
    ///
    /// The fr carrier for the dsh reference's row release after
    /// `waitForExit`: the consumer owns the handle as long as it may
    /// still read the collected streams, so retirement is an explicit
    /// last use rather than a side effect of the wait. Unknown handles
    /// are a no-op.
    pub const METHOD_DISPOSE: u32 = 9;
    /// `{}` -> `{}` — synchronous force-stop of every live managed range.
    ///
    /// The host-exit leg (the dsh `process.prependListener('exit')` arm):
    /// the shutdown grace has expired, so the TERM ladder cannot run and
    /// each range's tree is `SIGKILLed` directly. Idempotent; never blocks on
    /// a child.
    pub const METHOD_HOST_EXIT: u32 = 10;
    /// `{handle, stream, timeout_ms}` → `{data: base64, eof}` — one bounded
    /// read from a streamed (`pipe`) output disposition.
    ///
    /// The raw-pipe counterpart of [`METHOD_WAIT_OUTPUT`]: a spawn whose
    /// stdout/stderr is the `"pipe"` disposition exposes no collector, and
    /// this method parks up to `timeout_ms` for the next raw chunk (at most
    /// one bounded pipe chunk), answering it base64-encoded with `eof` when
    /// the pipe closed. A handle without a streamed stream refuses; the
    /// reader applies backpressure (one chunk in flight per stream).
    pub const METHOD_READ_STREAM: u32 = 11;
}

/// The `'jobs'` service face (owner crate `fr-shell`).
pub mod jobs {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "jobs";
    /// Shell metadata echo.
    pub const METHOD_DESCRIBE: u32 = 1000;
    /// List caller-owned and unowned jobs in registration order.
    pub const METHOD_LIST: u32 = 1001;
    /// Project one job without changing its cursor.
    pub const METHOD_GET: u32 = 1002;
    /// Consume the ring from the model cursor (the `result` rides the
    /// first post-settlement read).
    pub const METHOD_READ: u32 = 1003;
    /// Read retained output at an absolute offset without moving the
    /// model cursor.
    pub const METHOD_READ_AT: u32 = 1004;
    /// Request cancellation, then mark the job stopping.
    pub const METHOD_KILL: u32 = 1005;
    /// Wait for settlement or the bounded timeout (slice waits only —
    /// the instance lock spans each call).
    pub const METHOD_WAIT: u32 = 1006;
    /// Drop one settled job's record from the visible set.
    pub const METHOD_REMOVE: u32 = 1007;
    /// Kill every job registered under one tool call (the caller-abort
    /// kill carrier; idempotent against settled or absent jobs).
    pub const METHOD_KILL_BY_TOOL_CALL: u32 = 1008;
    /// Subscribe one session's visible-set lifecycle feed (the web
    /// `job.list` stream's change half; the dsh `registry.events`
    /// subscription projected onto the wire).
    ///
    /// `{sessionId?}` → `{token, cursor}`. The registry queues one
    /// watermark entry per lifecycle commit that touches a visible job
    /// (registration, progress, stopping request, settlement, removal —
    /// the dsh rows cadence: output appends never refresh the roster),
    /// coalesced over the 100 ms flush window; the web adapter's poll
    /// reads `METHOD_ROWS` at the returned cursor.
    pub const METHOD_LIFECYCLE_SUBSCRIBE: u32 = 1009;
    /// `{token, cursor, sessionId?}` →
    /// `{changed: bool, cursor: u64, rows?: JobView[]}`.
    ///
    /// The whole visible set when `changed`, keyed camelCase (the dsh
    /// `JobListFrame.rows` shape; the model's consuming read keeps its
    /// existing value shape).
    pub const METHOD_ROWS: u32 = 1010;
    /// `{sessionId?, jobId, from?}` → `{token, opened:{job, from}}` or
    /// the value-shaped refusal (`job/not-found`; the safe-integer
    /// offset check verbatim).
    pub const METHOD_FOLLOW_OPEN: u32 = 1011;
    /// `{token, cursor}` → `{frames:[output|status], cursor, closed}`.
    ///
    /// Coalesced `output` chunks (64 KiB frame budget, one larger chunk
    /// ships whole), then the terminal `status` once settled and drained
    /// (`closed: true` after it).
    pub const METHOD_FOLLOW_POLL: u32 = 1012;
    /// `{sessionId, jobId}` → `{outcome:'requested'|'already-finished'}`
    /// or the `job/not-found` value (the human kill; the reason records
    /// `cancelled by the user` verbatim).
    pub const METHOD_WEB_KILL: u32 = 1013;
    /// Registers one externally driven producer job (`{kind, label, owner?,
    /// toolCall?, outputLimitBytes?, cancel}` → `{jobId}`).
    ///
    /// The producer lives in another plugin and drives append/progress/settle
    /// over this wire face (the fr carrier for the dsh `jobs.start` closure).
    pub const METHOD_REGISTER_EXTERNAL: u32 = 1014;
    /// `{jobId, text, channel?}` → `{}` — append one producer output chunk.
    pub const METHOD_APPEND: u32 = 1015;
    /// `{jobId, line}` → `{}` — replace the live progress line.
    pub const METHOD_PROGRESS: u32 = 1016;
    /// `{jobId, outcome:{status, detail?, result?}}` → `{}` — settle the
    /// externally driven job with its terminal outcome.
    pub const METHOD_SETTLE: u32 = 1017;
}

/// The `'shell'` service face (owner crate `fr-shell`).
pub mod shell {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "shell";
    /// Shell metadata echo.
    pub const METHOD_DESCRIBE: u32 = 2000;
    /// The mounted executor's default sandbox mode (`{}` →
    /// `{mode: word | null}`) — the capability fact dsh exposes as
    /// `ctx.shell.sandboxMode`.
    pub const METHOD_SANDBOX_MODE: u32 = 2001;
    /// Apply implementation defaults and caps to one request.
    pub const METHOD_RESOLVE: u32 = 2002;
    /// Register the command as a job and spawn it (the dsh bash tool's
    /// `startJob`, absorbed into the seam because the output-source
    /// closures cannot cross the wire).
    pub const METHOD_START: u32 = 2003;
    /// The foreground projection of one absorbed job's process (the dsh
    /// tool's `process.result()`; the batch-2 promote path's
    /// settled-while-waiting arm consumes it).
    pub const METHOD_RESULT: u32 = 2004;
}

/// The `'fs'` service face (Q93-A + Q16b-3B rulings).
///
/// Owner crate `fr-tools-builtin`. The method band is this artifact's
/// 1000+ range (the fr-shell jobs precedent: the per-artifact method
/// space is unique across the whole export table, so the domain band
/// starts past the tool segments at 20-82). The vocabulary mirrors dsh
/// `@deepseek-ai/dsh-fs` verbatim: opaque `targetKey`/`version`
/// strings, the 13-code `FsErrorCode` taxonomy, and the atomic
/// write/edit outcomes.
pub mod fs {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "fs";
    /// Face metadata echo (`{plugin, service, methods}`).
    pub const METHOD_DESCRIBE: u32 = 1000;
    /// Resolve a model/plugin path to `{target: {target_key, display_path}}`
    /// (request `{path, cwd?}`; the missing-suffix realpath walk of dsh
    /// `resolveLocalTarget`).
    pub const METHOD_RESOLVE: u32 = 1001;
    /// `{target}` → `{path}` — the canonical absolute path a subprocess
    /// in this execution world can open (the opaque key spelled out).
    pub const METHOD_PROCESS_PATH: u32 = 1002;
    /// `{hostPath}` → `{path: string | null}` — the host-path mapping
    /// (the local backend resolves absolute spellings, else `null`).
    pub const METHOD_PROCESS_PATH_FROM_HOST_PATH: u32 = 1003;
    /// `{target}` → `{url}` — the canonical `file:` URI.
    pub const METHOD_FILE_URL: u32 = 1004;
    /// `{parent, child}` → `{contained: bool}` — canonical containment
    /// without exposing target keys.
    pub const METHOD_CONTAINS: u32 = 1005;
    /// `{target}` → `{info: {version, kind, size?} | null}`.
    pub const METHOD_STAT: u32 = 1006;
    /// `{path, cwd?}` → `{info: {version, kind, size?} | null}` without
    /// following the final symlink component.
    pub const METHOD_LSTAT: u32 = 1007;
    /// `{target}` → `{text}` — the whole decoded UTF-8 text (binary and
    /// invalid UTF-8 reject with the typed codes).
    pub const METHOD_READ_TEXT: u32 = 1008;
    /// `{target}` → `{chunks: [...]}` — the streamed whole-file text
    /// as decoded chunks in one bounded reply (the dsh async iterable
    /// materialized; in-crate consumers use the pull iterator instead).
    pub const METHOD_STREAM_TEXT: u32 = 1009;
    /// `{target, max_bytes}` → `{bytes: base64}` — raw bytes with the
    /// inclusive cap (`FS_TOO_LARGE` past it).
    pub const METHOD_READ_BYTES: u32 = 1010;
    /// `{target, offset, length}` → `{bytes: base64}` — one raw window.
    pub const METHOD_READ_BYTE_RANGE: u32 = 1011;
    /// `{target}` → `{entries: [...]}` — direct children in stable name
    /// order.
    pub const METHOD_LIST_DIR: u32 = 1012;
    /// `{target, content, expected?, policy?}` → the write
    /// outcome (`{operation, version, before, after}`).
    pub const METHOD_WRITE_TEXT: u32 = 1013;
    /// `{target, edit, expected?, policy?}` → the edit outcome
    /// (`{version, before, after}`).
    pub const METHOD_EDIT_TEXT: u32 = 1014;
    /// `{target}` → the dsh base-contract refusal (`Filesystem watching
    /// is not supported by this provider.`) — the fs-local watcher
    /// override lands with its first consumer (the Q105′A sequencing).
    pub const METHOD_WATCH: u32 = 1015;
    /// `{path}` → `{created: true}` — one non-recursive directory create.
    ///
    /// The dsh browse backend's `mkdir(target)` primitive (the
    /// directoryPicker createDirectory face is its first consumer). An
    /// existing directory refuses with the typed `FS_IO_ERROR` body
    /// carrying the dsh `directory-exists` classification input; a
    /// missing parent fails the create (the dsh `mkdir(target)` shape).
    pub const METHOD_MKDIR: u32 = 1016;
}

/// The `'spill-store'` service face (the Q16b-2A seam ruling).
///
/// The owner crate is `fr-compaction` at Phase 17 — the face exists now
/// so the search tools ship their final-form consumption. Vocabulary
/// mirrors dsh `@deepseek-ai/dsh-spill`'s `SaveTextSpill`/`SpillRef`.
pub mod spill_store {
    /// The provided service name consumers require.
    pub const SERVICE_NAME: &str = "spill-store";
    /// Persist one complete formatted result (`SaveTextSpill`) → the
    /// reference (`{locator, bytes, retrievalHint}`).
    pub const METHOD_SAVE_TEXT: u32 = 4;
}

/// The `'attachments'` service face (the Q16b-1A durable-store seam).
///
/// Vocabulary mirrors dsh `@deepseek-ai/dsh-attachment`'s store face:
/// the limits snapshot the tool bodies read, and the image save the
/// `read_image` tool calls. Byte payloads ride `crate::base64`.
pub mod attachments {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "attachments";
    /// Face metadata echo (`{plugin, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 1;
    /// `{data: base64, mediaType, name?}` → the durable reference
    /// (`ImageAttachmentRef` wire form; the dsh `saveImage`).
    pub const METHOD_SAVE_IMAGE: u32 = 2;
    /// `{}` → the admission limits snapshot (the dsh imageLimits).
    pub const METHOD_IMAGE_LIMITS: u32 = 3;
    /// `{ref}` → `{path: string | null}` — the provider-owned normalized
    /// object's host path (the dsh `imageHostPath`; `null` when this
    /// backend is not host-file-backed).
    pub const METHOD_IMAGE_HOST_PATH: u32 = 4;
    /// `{images: [{data, mediaType, name?}]}` → `{"refs": [ImageAttachmentRef]}`
    /// — validate every member, then publish the batch in order (the dsh
    /// `saveImages`; the M3 ACP prompt admission).
    pub const METHOD_SAVE_IMAGES: u32 = 5;
    /// `{ref}` → `{"ref": ImageAttachmentRef, "data": base64}` — read and
    /// integrity-verify one stored image (the dsh `readImage`; the M3 ACP
    /// assistant-image replay).
    pub const METHOD_READ_IMAGE: u32 = 6;
    /// `{data: base64, name?}` → the durable file reference
    /// (`FileAttachmentRef` wire form; the dsh `saveFile`).
    ///
    /// The TUI's `@path` mention resolves through this selector: the shell
    /// reads the referenced file and commits it verbatim, so the turn carries
    /// a `file` content block instead of a bare path string.
    pub const METHOD_SAVE_FILE: u32 = 7;
    /// `{ref}` → `{"ref": FileAttachmentRef, "data": base64}` — read and
    /// integrity-verify one stored file (the dsh `readFileStream` terminal
    /// verification: the stored byte count and digest must both match).
    ///
    /// The session-log export collects every `file` block a log names and
    /// writes the bytes under `files/<prefix>/<digest>/<name>`. The store
    /// already verified the digest when it published the object; this read
    /// re-verifies it so a log naming a corrupted or substituted object
    /// fails instead of exporting forged bytes.
    pub const METHOD_READ_FILE: u32 = 8;
    /// `{ref}` → `{path: string | null}` — the stored file object's host
    /// path (the dsh `fileHostPath`; `null` when this backend is not
    /// host-file-backed).
    ///
    /// The provider adapters' file-consumption projection resolves this
    /// path (then maps it into the execution world through the `fs`
    /// face) to build the deterministic handle text for `file` content
    /// blocks before dispatch (REQ-FR-LLM-14).
    pub const METHOD_FILE_HOST_PATH: u32 = 9;
    /// `{ref, target: {width, height, maxBytes}}` → one request-image
    /// version document (`variantId`, `attachment`, base64 `data`,
    /// `mediaType`, `bytes`, `width`, `height`, `depth`, `space`,
    /// `hasAlpha`).
    ///
    /// The provider adapters' `AttachmentRead` seam (dsh
    /// `ctx.get('attachments').readImageRequest`); fr-attachment owns the
    /// normalization pipeline, so the dylib boundary carries the
    /// route-chosen target and the encoded request bytes.
    pub const METHOD_READ_IMAGE_REQUEST: u32 = 10;
}

/// The `'storage-domain'` service face (the Q16c-3B fr-storage seam).
///
/// Owner crate `fr-storage`. The two-phase open protocol is the dsh
/// facility shape: the consumer validates the prepared snapshot's records
/// against its own schemas, then commits or refuses the open. The method
/// numbers are the owner's 0-11 band (the spill-store precedent: the
/// vocabulary module mirrors the owner's own selectors).
pub mod storage_domain {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "storage-domain";
    /// Face metadata echo.
    pub const METHOD_DESCRIBE: u32 = 0;
    /// Prepares one declared domain → the raw stored snapshot.
    pub const METHOD_OPEN: u32 = 1;
    /// Reads the validated full snapshot of one open domain.
    pub const METHOD_LOAD_ALL: u32 = 2;
    /// Reads one record (`{domain, table, key}` → `{value}`).
    pub const METHOD_GET_RECORD: u32 = 3;
    /// Snapshots one table's entries in insertion order.
    pub const METHOD_TABLE_ENTRIES: u32 = 4;
    /// Upserts one record durably.
    pub const METHOD_PUT_RECORD: u32 = 5;
    /// Deletes one record durably (`{deleted: bool}`).
    pub const METHOD_DELETE_RECORD: u32 = 6;
    /// Deletes a batch of records durably in one domain write
    /// (`{domain, table, keys}` → `{deleted: u64}`; the dsh
    /// `KvTable.deleteMany` count of present records removed).
    pub const METHOD_DELETE_RECORDS: u32 = 12;
    /// Writes the global singleton durably.
    pub const METHOD_SET_GLOBAL: u32 = 7;
    /// Reads the global singleton.
    pub const METHOD_GLOBAL_GET: u32 = 8;
    /// Closes one open domain.
    pub const METHOD_CLOSE: u32 = 9;
    /// Commits one prepared open after consumer validation.
    pub const METHOD_COMMIT: u32 = 10;
    /// Refuses one prepared open after an invalid record.
    pub const METHOD_REFUSE: u32 = 11;
}

/// The `'llm'` service face (the fr-llm shell's provided service).
///
/// The generation trio rides the runtime generation hub; the
/// resolve-model-info arm (the Q16b-1A route gate's seam) resolves one
/// route's exact model metadata without starting a generation.
pub mod llm {
    /// The provided service name consumers inject (PRD :336 `inject llm`).
    pub const SERVICE_NAME: &str = "llm";
    /// Face metadata echo (`{name, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 1;
    /// `{request: CallConfig}` → the prepared-call binding (the
    /// runtime `prepareCall`).
    pub const METHOD_PREPARE_CALL: u32 = 2;
    /// `{request: GenerateOptions, preparedId?}` → `{generationId}`.
    pub const METHOD_BEGIN: u32 = 3;
    /// `{generationId}` → the buffered batches.
    pub const METHOD_DRAIN: u32 = 4;
    /// `{generationId}` → `{}`.
    pub const METHOD_ABORT: u32 = 5;
    /// `{provider, model}` → `WireModelInfo` — exact-route model metadata
    /// without starting a generation (the dsh `llm.resolveModelInfo`).
    pub const METHOD_RESOLVE_MODEL_INFO: u32 = 6;
    /// Per-occurrence route image pricing (`{provider, model, images}` →
    /// `{prices}`).
    ///
    /// The reply prices are `[{visualTokens, text}]`, or `null` when the
    /// route declares no pricing (the meter keeps the fixed heuristic).
    /// The dsh `imageRequestPricing` + `priceImages` pair merges into one
    /// call because the pricing object cannot cross the wire.
    /// Synchronous, no I/O.
    pub const METHOD_IMAGE_REQUEST_PRICING: u32 = 7;
    /// The exact file handle text the request dispatch uses
    /// (`{ref}` → `{text, resolved}`; the dsh `fileRequestText`).
    ///
    /// The face resolves the same execution-world chain the dispatch
    /// projection uses (`fileReadPath`: attachments `fileHostPath` then the
    /// in-process `world_path` local mapping, or the remote world's
    /// no-path arm), so the answer is the resolved arm whenever that chain
    /// succeeds and the no-path arm otherwise — the meter prices the text
    /// the requests actually carry. It never requires the fs face (whose
    /// instance lock a tool approval wait can hold for minutes).
    /// `resolved` is `false` on the no-path arm so a caching caller does
    /// not pin a transient resolution failure forever.
    pub const METHOD_FILE_REQUEST_TEXT: u32 = 8;
    /// `{provider, service}` → `{}` — register one provider route.
    ///
    /// The runtime-registry slice: the provider key maps to the provider
    /// plugin's own generation-face service name, and the caller is the
    /// provider plugin's `setup` (the dsh in-process adapter
    /// registration's channel-side carrier).
    pub const METHOD_REGISTER_ROUTE: u32 = 9;
    /// Emit: the provider generation face's pull-now notification.
    ///
    /// Payload `{sessionId, generationId}` (fr-own carrier: the dsh
    /// runtime consumes its adapter in process, so dsh has no
    /// counterpart; the payload shape is the Q84-B2 notification twin).
    pub const EVENT_PROVIDER_CHUNK_READY: &str = "llm/provider-chunk-ready";
    /// `{}` → `{"providers": [{"id", "name"}]}` — the registered provider
    /// routes (the dsh `llm.listProviders`; the M3 ACP config catalog).
    pub const METHOD_LIST_PROVIDERS: u32 = 10;
    /// `{provider}` → `{"models": [{"id", "name", "description"?}]}` — the
    /// adapter's advisory catalog for one provider (the dsh
    /// `llm.listModels`; an unavailable catalog answers an empty list).
    pub const METHOD_LIST_MODELS: u32 = 11;
    /// `{generationId}` → `{}` — discard one generation's buffer and
    /// retire it without a terminal drain.
    ///
    /// The fr carrier for the dsh reference's garbage collection: dsh
    /// hands the caller a closure and the stream dies with the caller's
    /// reference, while the fr hub must be told explicitly that nobody
    /// will drain again. `abort` keeps meaning "cancel, the settlement
    /// still drains through" (the compaction and title paths classify
    /// that terminal), so release stays a separate verb. Unknown and
    /// already-retired ids are no-ops (best effort, like `abort`).
    pub const METHOD_RELEASE: u32 = 12;
    /// `{}` → `{"providers": [WireConfigurableProvider]}` — every declared
    /// configurable provider, registered or dormant (the dsh
    /// `llm.listConfigurableProviders`; the M5 settings page's provider
    /// directory).
    pub const METHOD_LIST_CONFIGURABLE: u32 = 13;
    /// `{providers: [WireConfigurableProvider]}` → `{}` — register one
    /// plugin's directory slice (the dsh `registerConfigurableProviders`).
    ///
    /// The validation is all-or-nothing and verbatim dsh (`INVALID_DIRECTORY`
    /// for an empty provider/displayName/settingsNs or an empty
    /// settingsPath segment, `DUPLICATE_DIRECTORY` for a provider already
    /// declared by another registration or twice in the candidate set); a
    /// refused candidate leaves the current entries serving.
    pub const METHOD_REGISTER_DIRECTORY: u32 = 14;
    /// `{settingsNs, request}` → `{"models": [WireDiscoveredModel]}` —
    /// interrogate one draft provider endpoint (the dsh
    /// `llm.discoverModels`).
    ///
    /// The callback registered by the owning provider plugin runs inside
    /// that plugin, so the HTTP I/O stays on its lock side.
    pub const METHOD_DISCOVER_MODELS: u32 = 15;
    /// `{}` → `{"backend": "local" | "ssh"}` — the active execution-world
    /// filesystem backend advertised by `fr-tools-builtin` at activation.
    ///
    /// Path-only consumers (the meter's file handle text and provider
    /// request projection) resolve the local mapping themselves so they
    /// never require `fr-tools-builtin`'s `fs` face while a tool call
    /// holds its instance lock across an approval wait.
    pub const METHOD_FS_BACKEND: u32 = 16;
    /// `{backend: "local" | "ssh"}` → `{}` — publish the active
    /// execution-world filesystem backend (`fr-tools-builtin` setup runs
    /// this before its `fs` service commits).
    pub const METHOD_SET_FS_BACKEND: u32 = 17;
    /// Wire error code: a draft provider interrogation refused or failed
    /// (the dsh `llm/model-discovery-rejected`; details
    /// `{settingsNs, baseURL?}`).
    pub const CODE_MODEL_DISCOVERY_REJECTED: &str = "llm/model-discovery-rejected";
}

/// The `'llm-deepseek'` generation-face service (owner crate
/// `fr-llm-deepseek`; the runtime-registry registration names it as the
/// face behind the `deepseek-official` provider route).
pub mod llm_deepseek {
    /// The provided service name the runtime-registry registration
    /// points at.
    pub const SERVICE_NAME: &str = "llm-deepseek";
    /// The provider key the route registers under (the dsh base patch's
    /// `agent-default-model` provider value verbatim, base/cordis.patch.yml:90-94).
    pub const PROVIDER_KEY: &str = "deepseek-official";
}

/// The `'llm-openai'` generation-face service (owner crate
/// `fr-llm-openai`; the runtime-registry registration names it as the
/// face behind the `openai` provider route).
pub mod llm_openai {
    /// The provided service name the runtime-registry registration
    /// points at.
    pub const SERVICE_NAME: &str = "llm-openai";
    /// The default provider key the route registers under; routes are
    /// hand-declared in the plugin's `providers` config.
    pub const PROVIDER_KEY: &str = "openai";
}

/// The `'llm-anthropic'` generation-face service (owner crate
/// `fr-llm-anthropic`; the runtime-registry registration names it as the
/// face behind the `anthropic` provider route).
pub mod llm_anthropic {
    /// The provided service name the runtime-registry registration
    /// points at.
    pub const SERVICE_NAME: &str = "llm-anthropic";
    /// The default provider key the route registers under; routes are
    /// hand-declared in the plugin's `providers` config.
    pub const PROVIDER_KEY: &str = "anthropic";
}

/// The `'token-meter'` service face (owner crate `fr-token-meter`).
///
/// The PRD 4.5 row and 19.2 entry 37 erratum: the replay-metering
/// authority the compaction trigger, selection, and shrink gates
/// consume. Method numbering is per-service (the permission-presets
/// precedent: one artifact export table, one band per service face);
/// the three fold selectors are this plugin's projection-unit endpoints
/// the session-projections relay invokes under the runtime grant
/// (Q110′A′).
pub mod token_meter {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "token-meter";
    /// Face metadata echo (`{name, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// `{id, requestHeader?}` → `TokenMeasurement` (the dsh
    /// `tokenMeter.measure(session, requestHeader?)`).
    pub const METHOD_MEASURE: u32 = 1;
    /// `{message}` → `{tokens}` (the dsh instance face
    /// `tokenMeter.estimateMessage`).
    pub const METHOD_ESTIMATE_MESSAGE: u32 = 2;
    /// Full log → `{state}`: the `tokenUsage` projection unit (dsh
    /// stateVersion 2).
    pub const METHOD_FOLD_TOKEN_USAGE: u32 = 3;
    /// Full log → `{state}`: the `contextPressure` projection unit (dsh
    /// stateVersion 5).
    pub const METHOD_FOLD_CONTEXT_PRESSURE: u32 = 4;
    /// Full log → `{state}`: the `contextBreakdown` projection unit (dsh
    /// stateVersion 6).
    pub const METHOD_FOLD_CONTEXT_BREAKDOWN: u32 = 5;
    /// `{blocks: [ContentBlock]}` → `{tokens}` (the dsh instance face
    /// `estimateContent`).
    pub const METHOD_ESTIMATE_CONTENT: u32 = 6;
    /// `{state}` → `{value}`: the `tokenUsage` unit's wire view (`view:
    /// state => state.totals`).
    pub const METHOD_VIEW_TOKEN_USAGE: u32 = 7;
    /// `{state}` → `{value}`: the `contextPressure` unit's wire view (the
    /// published pressure/projection/capacity triple).
    pub const METHOD_VIEW_CONTEXT_PRESSURE: u32 = 8;
    /// `{state}` → `{value}`: the `contextBreakdown` unit's wire view
    /// (`view: state => state.breakdown`).
    pub const METHOD_VIEW_CONTEXT_BREAKDOWN: u32 = 9;
}

/// The `'terminals'` service face (the fr-shell PTY registry band; PRD
/// :127 verbatim seam list).
///
/// The method band is this artifact's 3000+ range (the jobs 1000+ and
/// shell 2000+ precedents: one export table, artifact-unique method
/// space). The lock discipline matches the bands: spawns ride the
/// backend's own startup bound, sends split into start/wait/cancel/read
/// slices the consumer drives, and closes block through the bounded
/// teardown ladder.
pub mod terminals {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "terminals";
    /// Face metadata echo.
    pub const METHOD_DESCRIBE: u32 = 3000;
    /// `{owner, type, name?, cwd?}` → the published spawn snapshot plus
    /// motd (bounded by the backend startup).
    pub const METHOD_SPAWN: u32 = 3001;
    /// `{owner, sessionId, text, submit}` → `{}` (starts the exclusive
    /// send; returns at once).
    pub const METHOD_START_SEND: u32 = 3002;
    /// `{owner, sessionId, timeoutMs}` → the settled send result or
    /// `{settled: false}` (the slice wait).
    pub const METHOD_SEND_WAIT: u32 = 3003;
    /// `{owner, sessionId}` → `{cancelled: bool}` (the dsh cancel leg).
    pub const METHOD_SEND_CANCEL: u32 = 3004;
    /// `{owner, sessionId}` → `{delta, truncated}` (consuming read).
    pub const METHOD_SEND_READ: u32 = 3005;
    /// `{owner, sessionId, offset?, count?}` → the scrollback page.
    pub const METHOD_READ: u32 = 3006;
    /// `{owner, sessionId, signal}` → `{delivered, targetPgid}`.
    pub const METHOD_SIGNAL: u32 = 3007;
    /// `{owner, sessionId, reason?}` → `{closed: bool}` (blocks through
    /// the bounded teardown; `false` = already closing).
    pub const METHOD_KILL: u32 = 3008;
    /// `{owner}` → `{sessions: [snapshot]}` (publication order).
    pub const METHOD_LIST: u32 = 3009;
    /// The absorbed background send (the dsh tool's `jobs.start` with
    /// the send pull source; the closure cannot cross the wire, so the
    /// job registration lives here — the `shell.start` judgment).
    pub const METHOD_SEND_BACKGROUND: u32 = 3010;
    /// Register the sidebar Agent-terminal backend from the
    /// `terminal-panel` plugin config (the dsh
    /// `ctx.terminals.registerBackend` effect; the backend lives next to
    /// the registry that owns the PTY sessions).
    ///
    /// Request: the kebab-case `terminal-panel` config document; reply
    /// `{token}` naming the registration for teardown.
    pub const METHOD_REGISTER_PANEL_BACKEND: u32 = 3011;
    /// Release one sidebar backend registration (`{token}` → `{removed}`).
    pub const METHOD_UNREGISTER_PANEL_BACKEND: u32 = 3012;
}

/// The `'terminals'` browser band (the W4-c web user-terminal face; the
/// dsh `api/terminal-controller` eight-`@Remote` set over the same
/// artifact's PTY kernel).
///
/// Method numbering continues the terminals artifact band in a disjoint
/// 4000+ browser range (the per-artifact method-space judgment: one
/// export table, artifact-unique). The adapter-poll faces follow the
/// workspace follow precedent: an open call mints the stream identity
/// and the opening frame(s), each poll drains the process-local queue
/// since `cursor`, and `closed: true` ends the generation. Error values
/// are the dsh `RemoteError` words verbatim
/// (`terminal/unavailable`, `terminal/control-unavailable` with
/// `{reason}`, `terminal/limit-reached` with `{limit}`) riding the
/// `{error: {code, message, details}}` value shape.
pub mod terminals_browser {
    /// The provided service name consumers inject (one service, two
    /// method bands — the descriptor `inject` row stays `terminals`).
    pub const SERVICE_NAME: &str = "terminals";
    /// `{agent}` → the `TerminalEnvironment` value (cwd read without
    /// filesystem validation plus the deployment limits).
    pub const METHOD_ENVIRONMENT: u32 = 4000;
    /// `{agent}` → the verified `TerminalShell[]` (default first, kind
    /// deduplicated; the dsh `shells` discovery face).
    pub const METHOD_SHELLS: u32 = 4001;
    /// `{sessionId}` → the retained `WebTerminalInfo[]` without
    /// activating an agent (the dsh `list`).
    pub const METHOD_LIST: u32 = 4002;
    /// `{agent, request{shellPath?, id, cols, rows}}` →
    /// `{terminal: WebTerminalInfo}` or the value-shaped refusal.
    ///
    /// The refusal arms: the identity regex, the dimensions, the
    /// idempotent open, the closed-ids permanent refusal, the
    /// limit-reached cap, and the spawn failure.
    pub const METHOD_CREATE: u32 = 4003;
    /// `{agent, id}` → `{streamId, open:{type:'retained'}}` — mints the
    /// retain stream identity and its opening frame (the hold ride).
    pub const METHOD_RETAIN_OPEN: u32 = 4004;
    /// `{streamId, cursor}` → `{frames, cursor, closed}` — the retain
    /// generation drains; `closed` when the terminal or its owner died.
    pub const METHOD_RETAIN_POLL: u32 = 4005;
    /// `{agent, id}` → `{streamId, open: snapshot}` — mints the attach
    /// stream identity, takes exclusive input control, and answers the
    /// opening `snapshot` frame (the screen recovery).
    pub const METHOD_ATTACH_OPEN: u32 = 4006;
    /// `{streamId, cursor}` → `{frames, cursor, closed}` — output,
    /// state, and ack frames since the cursor; consumes the stream's
    /// uplink queue (the `TerminalInput` commands) per poll.
    pub const METHOD_ATTACH_POLL: u32 = 4007;
    /// `{agent, id, title}` → `{}` or the title-refusal value (the dsh
    /// `rename` validation verbatim).
    pub const METHOD_RENAME: u32 = 4008;
    /// `{agent, id}` → `{}` — idempotent close; the identity joins the
    /// closed set permanently (a later create refuses).
    pub const METHOD_CLOSE: u32 = 4009;
    /// The read-only rendered screen page (dsh `TerminalController.readScreen`).
    ///
    /// `{sessionId, id, offset?, count?}` → `{text, totalLines, lineBegin,
    /// lineEnd, truncated}` or the value-shaped refusal.
    pub const METHOD_SCREEN_READ: u32 = 4010;
    /// The command-running probe (dsh `TerminalController.inspectActivity`).
    ///
    /// `{sessionId, id}` → `{activity: "idle" | "busy" | "unknown"}`.
    pub const METHOD_ACTIVITY: u32 = 4011;
    /// The session-id env var the spawned browser terminal carries (the
    /// dsh `DSH_SESSION_ID` face; FR-prefixed per the naming rules).
    pub const SESSION_ENV_VAR: &str = "FR_SESSION_ID";
    /// Return input control of an Agent terminal to its Agent (the dsh
    /// `TerminalController.handBack` Remote face).
    ///
    /// `{sessionId, id, confirmed}` → `{outcome: "returned" |
    /// "needs-confirmation" | "unavailable"}` or the value-shaped
    /// `terminal/unavailable` refusal.
    pub const METHOD_HAND_BACK: u32 = 4012;
    /// Opens one whole-roster watch generation (the dsh
    /// `TerminalController.watch` stream).
    ///
    /// `{sessionId}` → `{stream: {streamId, open: WebTerminalInfo[]}}`;
    /// the opening value is the current retained roster.
    pub const METHOD_WATCH_OPEN: u32 = 4013;
    /// Polls one watch generation: a whole roster value is queued when
    /// the retained set or any published terminal state changed since
    /// the last emitted roster.
    ///
    /// `{streamId, cursor}` → `{frames, cursor, closed}`; `closed` turns
    /// true when the terminal domain is disposed.
    pub const METHOD_WATCH_POLL: u32 = 4014;
}

/// The `'compaction'` service face (owner crate `fr-compaction`).
///
/// The face exists now so the maintenance window's remote job and the
/// 17h `/compact` command can pin their consumption; the compact-now
/// arm lands with its batch. Method numbering is per-service (the
/// permission-presets precedent).
pub mod compaction {
    /// The provided service name consumers require.
    pub const SERVICE_NAME: &str = "compaction";
    /// Face metadata echo.
    pub const METHOD_DESCRIBE: u32 = 0;
    /// The idle-session manual compaction (the dsh `compactNow`; the
    /// `/compact` command's behavior face).
    ///
    /// Request `{sessionId, sourceCommandId?}` → reply
    /// `{result: <CompactionResult> | null}`; a classified manual-compaction
    /// failure rides the failed-status document
    /// `{"manualCompactionError": {code, message}}` (the dsh thrown
    /// `ManualCompactionError`, the llmError face precedent). Any other
    /// failure is a transport diagnostic.
    pub const METHOD_COMPACT_NOW: u32 = 1;
    /// Spill-policy `tools/post-execute` callback endpoint (the Q101′A
    /// post-execute two-leg frame the spill arm speaks).
    pub const METHOD_SPILL_POST_EXECUTE: u32 = 2;
    /// Spill-policy `tools/ptc-dispatch-log` callback endpoint (the Q101′A
    /// dispatch-log segment; its invocation point is the Phase 18 bridge).
    pub const METHOD_SPILL_DISPATCH_LOG: u32 = 3;
}

/// The `credentials` service (dsh `CredentialProvider`, the `ctx.credentials`
/// seam).
///
/// The reference half resolves environment-variable-shaped secret names
/// through the managed store over the ambient layers; the record half
/// stores per-plugin credential records. DTOs live in `fr-credentials`.
pub mod credentials {
    /// The service name (the dsh ctx key).
    pub const SERVICE_NAME: &str = "credentials";
    /// Resolve one reference (dsh `resolve`).
    pub const METHOD_RESOLVE: u32 = 0;
    /// Describe one reference without exposing the value (dsh `describe`).
    pub const METHOD_DESCRIBE: u32 = 1;
    /// Store one reference value (dsh `set`).
    pub const METHOD_SET: u32 = 2;
    /// Remove one reference (dsh `unset`).
    pub const METHOD_UNSET: u32 = 3;
    /// Read one record (dsh `readRecord`).
    pub const METHOD_READ_RECORD: u32 = 4;
    /// Describe one record (dsh `describeRecord`).
    pub const METHOD_DESCRIBE_RECORD: u32 = 5;
    /// Enumerate every stored record (dsh `listRecords`).
    pub const METHOD_LIST_RECORDS: u32 = 6;
    /// Compare-and-swap one record (the dsh `modifyRecord` wire projection:
    /// the in-process mutate callback is unrepresentable on the wire).
    pub const METHOD_MODIFY_RECORD: u32 = 7;
    /// Delete one record (dsh `deleteRecord`).
    pub const METHOD_DELETE_RECORD: u32 = 8;
}

/// The `'session-search'` service face (owner crate
/// `fr-session-search-sqlite`; the dsh `ctx.sessionSearch` seam).
///
/// The selectors sit in the 2100+ band: free of the session-data (2000),
/// session-stats (1900), time-context (1800), session-title (1700),
/// goals (1600), skills (1500), session-query (1400), user-questions
/// (1200) and projections/persistence bands of the shared artifacts.
///
/// Error replies carry the closed taxonomy code as a `"<CODE>: <message>"`
/// prefix (`fr_wire::session_search::parse_wire_error`).
pub mod session_search {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "session-search";
    /// Shell metadata echo (`{}`).
    pub const METHOD_DESCRIBE: u32 = 2100;
    /// Static capabilities and availability (`{}` →
    /// `{enabled, indexedFields, maxLimit}`).
    pub const METHOD_CAPABILITIES: u32 = 2101;
    /// Streamed cross-session search (`{query, options?}` →
    /// `{frames: [matches..., done]}`; the provider computes the frames and
    /// returns them in order).
    pub const METHOD_STREAM: u32 = 2102;
    /// Unary cross-session search (`{query, options?}` →
    /// `{items, hasMore, complete}`; the collector over `stream`).
    pub const METHOD_SEARCH: u32 = 2103;
    /// Single-session search (`{query}` →
    /// `{sessionId, cwd?, items, hasMore, complete}`).
    pub const METHOD_SEARCH_SESSION: u32 = 2104;
    /// Opens one streamed search.
    ///
    /// Request `{query, options?}` → `{token, frame, cursor, closed}`: the
    /// provider answers the first frame plus a poll token; the adapter tail
    /// drains the rest through `METHOD_STREAM_POLL` (dsh
    /// `SessionSearchProvider.stream` yields its frames one at a time).
    pub const METHOD_STREAM_OPEN: u32 = 2105;
    /// Drains one search stream (`{token, cursor}` →
    /// `{frames, cursor, closed}`).
    pub const METHOD_STREAM_POLL: u32 = 2106;
    /// Releases one search stream early (`{token}` → `{}`).
    pub const METHOD_STREAM_CLOSE: u32 = 2107;
}

/// The `'sessionAutoResume'` service face (owner crate
/// `fr-session-auto-resume`; the dsh `ctx.sessionAutoResume` seam).
///
/// The selectors occupy their own artifact band: describe/fold (projection
/// relay endpoint) plus the watch-open/watch-poll adapter tail and the
/// decision unary the Web recovery card drives.
pub mod session_auto_resume {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "sessionAutoResume";
    /// Face metadata echo (`{name, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// The `sessionAutoResumeTurn` unit's pure folding endpoint (full log to
    /// `{state}`; host-only unit with no wire view).
    pub const METHOD_FOLD: u32 = 1;
    /// Opens the watch view stream (`{}` → `{frames:[view], cursor}`).
    pub const METHOD_WATCH_OPEN: u32 = 2;
    /// Polls the watch view stream (`{cursor}` → `{frames, cursor, closed}`).
    pub const METHOD_WATCH_POLL: u32 = 3;
    /// Applies one user decision (`{resume, dismiss, acknowledge?}` → `{}`).
    pub const METHOD_DECIDE: u32 = 4;
}
