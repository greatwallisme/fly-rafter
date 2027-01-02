/// The `'agent'` service face (owner crate `fr-agent-loop`).
pub mod agent {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "agent";
    /// Queue one input with full target and wake control (dsh `send`).
    pub const METHOD_SEND: u32 = 0;
    /// Queue one steering input (dsh `steer`).
    pub const METHOD_STEER: u32 = 1;
    /// Queue one non-waking injection (dsh `inject`).
    pub const METHOD_INJECT: u32 = 2;
    /// Queue one follow-up input (dsh `followup`).
    pub const METHOD_FOLLOWUP: u32 = 3;
    /// Request cancellation (dsh `cancel`).
    pub const METHOD_CANCEL: u32 = 4;
    /// Shell metadata echo.
    pub const METHOD_DESCRIBE: u32 = 5;
    /// Query the session's loop status (reply carries the declared route).
    pub const METHOD_STATUS: u32 = 6;
    /// Open the remote maintenance window (`{sessionId}` → `{token}`).
    ///
    /// The dsh `runMaintenance(job)` closure cannot cross the wire, and a
    /// callback endpoint would re-enter the caller's instance
    /// (deterministic `STATUS_REENTRANCY`), so the window splits into
    /// begin/poll/end faces the remote job drives itself: begin performs
    /// the synchronous busy check (verbatim `already has active work`
    /// rejection) and commits the maintenance phase at the next driver
    /// park point, poll answers the window's abort flag, and end
    /// converges (idle + the dsh wake replay). A cancel during the
    /// window arms the abort flag the poll face answers — the dsh
    /// mid-flight signal with the one-drain-cycle notification latency
    /// the pull form costs.
    pub const METHOD_MAINTENANCE_BEGIN: u32 = 7;
    /// `{sessionId, token}` → `{aborted}` — the window's abort flag.
    pub const METHOD_MAINTENANCE_POLL: u32 = 8;
    /// `{sessionId, token}` → `{}` — close the window and converge.
    pub const METHOD_MAINTENANCE_END: u32 = 9;
    /// Creates the session and spawns its driver thread (the dsh
    /// `agents.create`; wire numbers are fr-own, the dsh face is
    /// in-process function calls).
    ///
    /// `{sessionId, cwd, meta?, seed?, inheritedEventCount?, provider?,
    /// model?, reasoningEffort?, maxTokens?}` → `{sessionId}`; the four
    /// route fields are the dsh `agentOptions` projection (Q9A). The
    /// optional `meta` is the caller's session metadata (the subagent
    /// child's `childSessionMeta` projection): the create arm merges the
    /// resolved `cwd` into it (dsh spreads the parent's header cwd) and
    /// forwards it verbatim; `seed`/`inheritedEventCount` are the fork
    /// seed prefix and its inherited cut (dsh `create.seed` /
    /// `create.inheritedEventCount`, Phase 19).
    pub const METHOD_CREATE: u32 = 10;
    /// Creates a session from supplied data (the dsh `agents.createFromData`).
    ///
    /// `{sessionId, cwd, meta?, seed?, inheritedEventCount?, provider?,
    /// model?, reasoningEffort?, maxTokens?, mode?}` → `{sessionId}`. Unlike
    /// [`METHOD_CREATE`], this arm accepts a non-empty `seed`/`meta.isSeeded`
    /// and an `inheritedEventCount`; `mode: "restore"` is rejected with
    /// `AGENT_INVALID_OPTIONS` (persisted sessions reopen through
    /// [`METHOD_RESUME`]).
    pub const METHOD_CREATE_FROM_DATA: u32 = 23;
    /// Adopts one persisted session and spawns its driver over the
    /// restored log (the dsh `agents.resume`).
    ///
    /// `{sessionId, provider?, model?, reasoningEffort?, maxTokens?,
    /// preopened?}` → `{sessionId}`; the route fields are the same
    /// `agentOptions` projection (Q9A). `preopened: true` tells the arm
    /// the caller already resumed the session through
    /// `session-persistence#session-resume` (the setup-phase seam: the
    /// caller applies permission presets while the restored session is
    /// live and unpublished, then attaches the driver without opening
    /// the log a second time). A resumed session continues where it stopped
    /// (dsh `selection.current = picked ?? loggedHeader.config`): a
    /// resume naming the logged route but no effort continues that
    /// route's explicit effort, and a resume naming no route at all runs
    /// the logged route and its effort from the first request on. A
    /// resume naming a *different* route runs that route from the first
    /// request and appends the `[model changed: …]` notice — fr honors
    /// the explicit route (the TUI's `/resume` passes the footer's model;
    /// dsh's resume options are controller defaults, not a pick — 2026-12-27
    /// ruling: keep fr's semantics).
    pub const METHOD_RESUME: u32 = 11;
    /// `{sessionId}` → `{live}` — liveness probe; never creates the
    /// session mailbox (the dsh `agents.get` liveness read).
    pub const METHOD_LIVE: u32 = 12;
    /// `{}` → `{sessionIds}` — the live Agent session ids (the dsh
    /// `agents.list()` read; the plan-mode load-time exit-tool offer).
    pub const METHOD_LIST: u32 = 26;
    /// Realm-spawned child handshake (`{"role":"child"}` → `{adopted: true}`).
    ///
    /// The parent activation calls it on its realm-spawned child before
    /// routing the session lifecycle into the realm; the first ADOPT
    /// adopts the `Child` role on an otherwise role-less activation
    /// (2026-11-06 18e `fiber_realm` ruling; the dsh per-session scope
    /// mount's wire face — dsh mounts the loop per session in a cordis
    /// scope, fr mounts it per session in a dougong realm).
    pub const METHOD_REALM_ADOPT: u32 = 13;
    /// `{sessionId, provider?, model?, reasoningEffort?}` → `{}` — apply
    /// one live selection to the session's future requests.
    ///
    /// This is the M3 ACP `session/set_config_option` face. Present route
    /// fields replace the declared ones; absent route fields stay. The
    /// effort is exactly what the selection names (the dsh pick rule): a
    /// selection without one runs the route at the provider default, so
    /// the previous effort never outlives the pick that set it — whether
    /// or not the route changed. An empty `provider`/`model` string
    /// refuses with `set-options: <field> must not be empty`. The
    /// selection is read per step at prompt assembly (the dsh
    /// `selection.assembled` snapshot): it lands on the next request of
    /// an idle agent or the next step of a running one, while a turn
    /// holding an admitted follow-up selection pin keeps that pin until
    /// the turn ends. The first request a switched route serves carries
    /// the dsh `[model changed: …]` notice.
    pub const METHOD_SET_OPTIONS: u32 = 14;
    /// `{sessionId}` → `{}` — dispose one live session's scope.
    ///
    /// This is the M3 ACP `session/close` face: the parent retires the
    /// session realm (its teardown joins the driver), while a child
    /// activation joins its local driver directly. Callers cancel and
    /// flush first.
    pub const METHOD_DISPOSE: u32 = 15;
    /// `{header, inheritedEventCount, events, seed, fromSeq}` → `{state}`.
    ///
    /// The session-projections relay's fold-call face for the
    /// `turnBoundary` and `inbox` registrations (dsh
    /// agent-loop/index.ts:378-380 registers the same pair). Pure: no
    /// outbound requires inside; the parent activation answers for any
    /// session, including realm children (the fold reads only the
    /// supplied rows).
    pub const METHOD_FOLD: u32 = 16;
    /// The same fold-call face for the `inbox` registration; one
    /// endpoint per registration because the request names no key.
    pub const METHOD_FOLD_INBOX: u32 = 17;
    /// `{sessionIds: [string]}` → `{live: {sessionId: bool}}` — the batch
    /// liveness read.
    ///
    /// One round trip answers a whole candidacy list, so a consumer that
    /// filters many stored headers (the ACP `session/list` page) issues one
    /// cross-plugin call instead of one per header. Every id is resolved
    /// with the single [`METHOD_LIVE`] rule (a registered realm at the
    /// parent, an attached driver at a child) and never creates a mailbox;
    /// an id absent from the reply is simply not live.
    pub const METHOD_LIVE_SET: u32 = 18;
    /// `{sessionId, itemId, action}` → `{accepted, found?}` — mutate one
    /// still-pending inbox occurrence (the dsh `agent.inbox.replace` /
    /// `remove` / `steer` closure face).
    ///
    /// The wire action is `{kind:'edit', content:[TextBlock]}`,
    /// `{kind:'remove'}`, or `{kind:'steer'}`. A non-pending id answers
    /// `{accepted:false, found:false}` so the adapter maps it to
    /// `session/queue-item-not-found`; the durable splice itself rides the
    /// loop inbox (one `agent/inbox/spliced` append), exactly as `steer`
    /// and `followup` do.
    pub const METHOD_INBOX_MUTATE: u32 = 19;
    /// Clears every pending inbox occurrence for one live agent (`{sessionId}`
    /// → `{cleared:true}`; the dsh `agent.inbox.clear()` carrier the subagent
    /// fork step uses so inherited queued input is not processed).
    pub const METHOD_INBOX_CLEAR: u32 = 27;
    /// Prepends one message at the head of the next-step inbox queue.
    ///
    /// `{sessionId, message, wakeup?}` → `{queued:true}`; the dsh
    /// `agent.inbox.prepend('next-step', message)` face the goal-round driver
    /// uses to restore other claimed messages without reordering them.
    /// `wakeup: true` additionally starts a turn when the loop is idle (the
    /// fr asynchronous-restore equivalent of dsh's synchronous prepend
    /// becoming visible before turn-end); it defaults to false. A message id
    /// already pending in either queue is skipped (the dsh
    /// `restoreOtherClaimed` guard).
    pub const METHOD_INBOX_PREPEND: u32 = 28;
    /// Prompt-variable provider endpoint: `{{provider}}` (dsh agent-loop
    /// init registers the `provider` variable reading
    /// `context.modelSelection?.provider ?? context.agent?.options.provider`).
    ///
    /// The system-prompt service calls this endpoint with the serialized
    /// assemble context; the reply is the JSON string or `null`.
    pub const METHOD_PROMPT_VARIABLE_PROVIDER: u32 = 24;
    /// Prompt-variable provider endpoint: `{{model}}` (the same fallback
    /// over `model`).
    pub const METHOD_PROMPT_VARIABLE_MODEL: u32 = 25;
}

/// The `'session-persistence'` service face (owner crate `fr-session`).
pub mod session_persistence {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "session-persistence";
    /// Declare durable event type names at activation time.
    pub const METHOD_DECLARE_EVENT_TYPES: u32 = 0;
    /// Shell metadata echo.
    pub const METHOD_DESCRIBE: u32 = 1;
    /// Create a session (prepare + ownership + publish).
    pub const METHOD_SESSION_CREATE: u32 = 2;
    /// Append one typed event.
    pub const METHOD_SESSION_APPEND: u32 = 3;
    /// Run the flush checkpoint for one session.
    pub const METHOD_SESSION_FLUSH: u32 = 4;
    /// Fork one live session.
    pub const METHOD_SESSION_FORK: u32 = 5;
    /// Resume a stored session.
    pub const METHOD_SESSION_RESUME: u32 = 6;
    /// Rebuild a session in memory from a seed payload.
    pub const METHOD_SESSION_RESTORE: u32 = 7;
    /// Dispose one live session (`{id}` -> `{disposed}`).
    ///
    /// The boundary carrier for the dsh `detachSession` disposal tail:
    /// consuming the retained capability removes the store entry, publishes
    /// the paired `session/disposed` edge, and releases the write lease so
    /// a later `session/resume` of the same id succeeds. Unknown ids are a
    /// no-op with `disposed: false`.
    pub const METHOD_SESSION_DISPOSE: u32 = 12;
    /// Drain the outbound mirror lane.
    pub const METHOD_SESSION_DRAIN: u32 = 8;
    /// Read one live session's log slice (Q107-A).
    ///
    /// The reply carries `events`/`total`/`header`/`inheritedEventCount`
    /// plus the fr-own `surface` field — the ordered surface seq list the
    /// driver's restore folds consume (fr-additive; the dsh face is
    /// in-process and hands the projection objects directly).
    pub const METHOD_SESSION_READ: u32 = 9;
    /// `{id}` → `{"header": EpochHeader | null}` — the log's latest
    /// `request/header` snapshot (the dsh `session.requestHeader()`; the
    /// Q16b-1A route-gate seam).
    pub const METHOD_REQUEST_HEADER: u32 = 10;
    /// `{id}` → `{"history": ToolHistory}` — the folded tool declaration
    /// history (the dsh `session.toolHistory()` in-process read; fr-own
    /// wire arm, the dsh face is an in-process fold).
    pub const METHOD_TOOL_HISTORY: u32 = 11;
    /// `{id}` → `{"generation": u64}` — the surface content generation
    /// (the dsh `session.surfaceGeneration` in-process read; fr-own wire
    /// arm).
    pub const METHOD_SURFACE_GENERATION: u32 = 14;
    /// `{id}` → `{"messages": [Message]}` — the derived message
    /// projection (the dsh `session.deriveMessages()` in-process read;
    /// fr-own wire arm).
    pub const METHOD_DERIVE_MESSAGES: u32 = 15;
    /// `{id}` → `{"context": RequestContextData | null}` — the last
    /// `request/context` event, folded incrementally on the session.
    ///
    /// fr-own wire arm; the driver compares it per request assembly, and a
    /// full-log pull per step was a measured cost (bug.md R1).
    pub const METHOD_REQUEST_CONTEXT: u32 = 16;
    /// `{id}` → `{"events": [SessionEvent]}` — the surviving `system/message`
    /// surface nodes in surface order (fr-own wire arm).
    ///
    /// The system-prompt projection folds exactly these, and a full-log pull
    /// per step was a measured cost — bug.md R1. Only system nodes cross,
    /// never the user/assistant/tool-result transcript.
    pub const METHOD_SYSTEM_NODES: u32 = 17;
    /// `{}` → `{"sessions": [{"header": ...}]}` — the stored-session
    /// listing (the session-query corpus's persisted face).
    ///
    /// The selectors follow the projections band on the shared
    /// artifact: the in-process service serves this face, while the
    /// dylib shell stays declare/describe/projections only.
    pub const METHOD_PERSISTED_LIST: u32 = 1002;
    /// `{"id", "from"?, "to"?, "includeEvents"?}` →
    /// `{"log": {"header", "inheritedEventCount", "events", "total", "revision"}}`
    /// or `{}` — the balanced cold log (dsh `readColdSessionLog`).
    ///
    /// The log carries the stored events plus the interrupted-turn
    /// closers; a corrupt artifact fails with the
    /// `SessionPersistenceCorruptionError` text prefix (the dsh
    /// error-name check's wire form). The optional `from`/`to` slice and
    /// `includeEvents: false` probe keep long cold logs under the dsh ABI
    /// reply ceiling; the default (no range) remains the full balanced log.
    /// Paged replies also carry the stored artifact's `revision` token so
    /// read caches can invalidate on an out-of-band rewrite or generation
    /// swap; the legacy `{id}` reply keeps its exact shape.
    pub const METHOD_PERSISTED_COLD_READ: u32 = 1003;
    /// `{"types": ["...", ...]}` → `{"declared": n}` — the idempotent
    /// activation-time declare (the Q34A twin for re-activations).
    ///
    /// Types already known to the shared vocabulary are skipped, the
    /// unknown subset lands with the strict declare's admission. The
    /// strict [`METHOD_DECLARE_EVENT_TYPES`] refusal face stays unchanged;
    /// activations that share one process-wide vocabulary (the
    /// fiber-realm parent/child pair) use this arm so the redundant
    /// declaration never surfaces as a failed require.
    pub const METHOD_DECLARE_EVENT_TYPES_ENSURE: u32 = 1005;
    /// `{id}` → `{"header": EpochHeader | null}` — the stored log's latest
    /// `request/header` snapshot.
    ///
    /// This is the dsh `persistence.stat` + resumed
    /// `session.requestHeader()` pair, folded by the M3 ACP resume path to
    /// prefer the logged route over deployment config. `{}` answers an
    /// absent session (the cold-read absence shape); the selector sits past
    /// the projections band like the other persisted reads.
    ///
    /// Same numeric value as `session-projections::METHOD_RELEASE_BY_OWNER`
    /// and `fs::METHOD_STREAM_TEXT`: dispatch is per service name (each
    /// service face routes only its own selectors), so the reuse is
    /// documented, not a conflict.
    pub const METHOD_PERSISTED_REQUEST_HEADER: u32 = 1009;
    /// `{id}` → `{"text": "..."}` or `{}` — one stored session's log
    /// serialized as canonical JSONL (the dsh `serializeSessionLog` /
    /// `readSessionLogText` pair).
    ///
    /// The header line is rebuilt through the physical writer's
    /// `to_header_line` (the `type` discriminant, the constant version,
    /// and the `delegationDepth ?? 0` default all come from there), then
    /// one line per committed event with a trailing newline — the text
    /// the backend itself would read back. Absence answers `{}` (the
    /// cold-read absence shape). The selector sits past the projections
    /// band like the other persisted reads, and consumers that cannot
    /// link `fr-session` (entry plugins) get the canonical rules from
    /// this one owner instead of copying them.
    pub const METHOD_PERSISTED_EXPORT_TEXT: u32 = 1010;
    /// `{id, type, data}` → `{"seq": u64}` — appends one log-only event
    /// to a STORED session without constructing a live Session.
    ///
    /// The messageFeedback cold-write arm (the dsh `persistence.open(id,
    /// 'write')` → read/append/flush/close pair, one require).
    ///
    /// The event sequence continues the stored log's length, the
    /// timestamp is the service clock, and the write goes through the
    /// backend's single-writer lease — a live session's own write claim
    /// refuses with the same `AlreadyOwned` word an open('write') race
    /// gets, so the cold arm never interleaves a live driver's appends.
    /// The event type must be declared (the vocabulary read gate), and
    /// an unknown id refuses with the cold-read absence family's
    /// not-found text. The selector sits past the projections band like
    /// the other persisted faces.
    pub const METHOD_PERSISTED_COLD_APPEND: u32 = 1011;
    /// The balanced fork seed over an exact inclusive source prefix.
    ///
    /// `{source, boundary?}` → `{seed, inheritedEventCount, cwd,
    /// parentSession, agentPreset?, origin?}` (the dsh
    /// `SessionCommandController.fork` pre-create half: `observeSession` →
    /// boundary select → `buildForkSeed`). The source resolution is live-then-cold (`SESSION_READ` first, then
    /// `PERSISTED_COLD_READ`), so a cold session forks without resuming its
    /// Agent. An omitted boundary selects the latest completed-turn prefix
    /// (the dsh `latestCompletedPrefixBoundary`): the last `turn/end` seq
    /// advanced over the standalone rows that follow it, stopping before the
    /// next `turn/start`, an appended `user/message`, or an
    /// `agent/inbox/spliced`. The reply never writes and never mutates the
    /// source. The selector sits past the projections band like the other
    /// persisted faces.
    pub const METHOD_SESSION_FORK_SEED: u32 = 1012;
    /// `{id}` → `{"deleted": bool}` — deletes one stored session artifact
    /// (fr-own persisted management method; refuses a live session).
    pub const METHOD_PERSISTED_DELETE: u32 = 1013;
    /// `{}` → `{"delete": bool}` — the backend's deletion capabilities.
    ///
    /// dsh `SessionPersistence.capabilities()`; a backend with shared fork
    /// segments reports `delete: false`.
    pub const METHOD_PERSISTED_CAPABILITIES: u32 = 1014;
    /// `{id}` → `{"reservation": string}` — reserves a stored session.
    ///
    /// dsh `reserveDeletion()`: the write claim and directory leases stay
    /// held until the reservation deletes or releases; a live session or a
    /// held reservation refuses.
    pub const METHOD_PERSISTED_RESERVE_DELETION: u32 = 1015;
    /// `{reservation}` → `{"deleted": bool}` — deletes the reserved artifact
    /// (dsh `SessionDeletionReservation.delete()`); the reservation is
    /// consumed.
    pub const METHOD_PERSISTED_RESERVATION_DELETE: u32 = 1016;
    /// `{reservation}` → `{"released": bool}` — releases the reservation
    /// without deleting (dsh `release()`; idempotent).
    pub const METHOD_PERSISTED_RESERVATION_RELEASE: u32 = 1017;
    /// `{id}` → `{"header": SessionHeader, "revision"?: string}` or `{}` —
    /// one stored session's immutable header (the dsh `persistence.stat`
    /// single-record read; absence answers the cold-read empty object).
    ///
    /// The selector sits past the projections band like the other persisted
    /// faces.
    pub const METHOD_PERSISTED_STAT: u32 = 1019;
    /// `{}` → `{"persistenceId": string | null}` — the store identity
    /// (dsh `SessionPersistence.persistenceId`: the JSON pair
    /// `[kind, root]`; `null` when the backend has no stable store key).
    ///
    /// The session-search provider keys its default disposable index path
    /// by this identity, so two stores never share one index file.
    pub const METHOD_PERSISTED_IDENTITY: u32 = 1018;
}

/// The `'session-query'` service face (owner crate `fr-tools-builtin`;
/// the dsh `ctx.sessionQuery` seam).
///
/// Q16d-2A: the M1 engine is the core port with the search-disabled
/// terminal state, and the cross-boundary face carries the one method a
/// non-tool consumer needs: the headless `--session-id` cold observation
/// (the Phase 18 arm is real — the corpus seams it needs land with this
/// batch). The remaining engine methods serve the in-crate tool bodies.
pub mod session_query {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "session-query";
    /// `{"id"}` → `{"source": "live"|"prepared", "header",
    /// "inheritedEventCount", "events"}` — one exact observation (dsh
    /// `observeSession`; the headless adoptability read).
    ///
    /// The selector sits in the 1400+ band (the disjoint method-space
    /// judgment).
    pub const METHOD_OBSERVE: u32 = 1400;
    /// Shell metadata echo (`{}`) — the shared describe arm the owning
    /// plugin answers for every provided service (the runner's service
    /// presence double-check rides it).
    pub const METHOD_DESCRIBE: u32 = 0;
}

/// The `'skills'` service face (owner crate `fr-tools-builtin`; the dsh
/// `ctx.skills` seam name verbatim).
///
/// One method: the pre-step transform the agent loop consumes after its
/// waterfall and before instruction folding — `{session, messages}` →
/// `{messages}` (the skill catalog maintenance plus `/name` gesture
/// injections).
pub mod skills {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "skills";
    /// `{"session", "messages"}` → `{"messages"}` — one pre-step
    /// transform (the durable catalog pass, then the gesture pass).
    ///
    /// The selector sits in the 1500+ band (the disjoint method-space
    /// judgment; the 2026-11-02 ruling keeps the single-method shape of
    /// the pre-step seam while dodging the artifact-local `0` slot).
    pub const METHOD_PRE_STEP: u32 = 1500;
    /// `{"session"}` → `{"skills": [{name, description, whenToUse?, userInvocable}]}`
    /// — the invocation-neutral catalog the client faces list so an operator
    /// can pick a skill by name (the TUI `/` menu).
    ///
    /// The body a skill would inject is resolved later by the pre-step
    /// gesture pass, which recognizes the leading `/name` in the submitted
    /// text; this selector only answers WHAT can be named.
    pub const METHOD_LIST: u32 = 1501;
    /// `{name, list: {service, method}, get: {service, method}}` →
    /// `{token}` — register one remote skill provider.
    ///
    /// This is the dsh `ctx.skills.registerProvider` across the wire; the
    /// provider's endpoints are called back over `require`.
    pub const METHOD_REGISTER_PROVIDER: u32 = 1502;
    /// `{token}` → `{}` — unregister one remote skill provider by token.
    pub const METHOD_UNREGISTER_PROVIDER: u32 = 1503;
}

/// The `'user-questions'` service face (owner crate `fr-tools-builtin`;
/// the dsh `ctx.userQuestions` seam).
pub mod user_questions {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "user-questions";
    /// Ask the scoped answerer waterfall and wait for the human's
    /// answer (dsh `UserQuestionService.ask`).
    ///
    /// The selectors sit in the 1200+ band: one artifact serves several
    /// services over one export table, so the method space stays
    /// disjoint (the fr-session judgment).
    pub const METHOD_ASK: u32 = 1200;
    /// Foreground wait whose first settlement the Client decides
    /// (dsh `UserQuestionService.askTimed`; the pending result maps the
    /// `ASK_TIMED_OUT` code).
    pub const METHOD_ASK_TIMED: u32 = 1201;
    /// Append one answerer endpoint to the registration-ordered chain
    /// (`{endpoint: {service, method}}` → `{token}`; the M2 TUI
    /// registration face, the fr-approval precedent).
    pub const METHOD_REGISTER_ANSWERER: u32 = 1202;
    /// Remove one answerer endpoint by token (`{token}` → `{}`).
    pub const METHOD_UNREGISTER_ANSWERER: u32 = 1203;
    /// Answer one continued question (`{agent, callId, answer}` → `true` /
    /// `false` / error reply; the dsh `UserQuestionService.answer` at
    /// interaction/user-questions/src/index.ts:164).
    ///
    /// The continued path the web `userQuestions.answer` remote composes.
    pub const METHOD_ANSWER: u32 = 1204;
    /// Read one foreground wait's status (`{agent, callId}` → `{wait: null}`
    /// or `{wait: {deadlineMs, settled}}`; the dsh `waits` map read the
    /// `attachWait` stream polls).
    pub const METHOD_WAIT_STATUS: u32 = 1205;
}

/// The `'goals'` service face (owner crate `fr-tools-builtin`; the dsh
/// `ctx.goals` seam the `/goal` command consumes).
///
/// The selectors sit in the 1600+ band (the disjoint method-space
/// judgment; free of the tool, fs, session-query, skills and
/// user-questions bands of the shared builtin artifact).
pub mod goals {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "goals";
    /// Shell metadata echo (`{}`).
    pub const METHOD_DESCRIBE: u32 = 1600;
    /// Read the session's current goal (`{agent}` → `{goal: View|null}`).
    pub const METHOD_GET: u32 = 1601;
    /// Create a goal (`{agent, objective, max_goal_rounds?}` → `{goal: View}`).
    pub const METHOD_CREATE: u32 = 1602;
    /// Replace a goal objective (`{agent, id, revision, objective}` → `{goal: View}`).
    pub const METHOD_EDIT: u32 = 1603;
    /// Pause a goal (`{agent, id, revision}` → `{goal: View}`).
    pub const METHOD_PAUSE: u32 = 1604;
    /// Resume a goal (`{agent, id, revision}` → `{goal: View}`).
    pub const METHOD_RESUME: u32 = 1605;
    /// Clear a goal (`{agent, id, revision}` → `{}`).
    pub const METHOD_CLEAR: u32 = 1606;
    /// Mark a current non-complete goal complete and disarm it
    /// (`{agent, id, revision}` → `{goal: View}`; the dsh
    /// `@Remote('complete')` at goal/goal/src/index.ts:390).
    ///
    /// The selector completes the 1600 band: the service face now covers
    /// every @Remote goal method.
    pub const METHOD_COMPLETE: u32 = 1607;
    /// Remove process-local continuation authority without changing the
    /// durable phase or revision (dsh `goals.disarm`; `{agent}` →
    /// `{goal: View|null}`).
    pub const METHOD_DISARM: u32 = 1608;
    /// Mark an active goal blocked with a policy-owned explanation (dsh
    /// `goals.block`; `{agent, id, revision, code, message}` →
    /// `{goal: View}`).
    pub const METHOD_BLOCK: u32 = 1609;
}

/// The `'commands'` service face (owner crate `fr-commands`; the dsh
/// `ctx.commands` seam).
pub mod commands {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "commands";
    /// Shell metadata echo (`{}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// List the effective command descriptors (`{agent?}` →
    /// `{commands: [{name, description, hint?}]}`, name-ascending).
    pub const METHOD_LIST: u32 = 1;
    /// Parse and execute one line (`{agent, rawInput, attachments?}` →
    /// `{matched: false}` or `{matched: true, commandId, result: {kind,
    /// text?}}`).
    pub const METHOD_EXECUTE: u32 = 2;
    /// Register one dynamic endpoint-backed command
    /// (`RegisterRequest` → `{token}`).
    pub const METHOD_REGISTER: u32 = 3;
    /// Remove one dynamic command (`{token}` → `{removed}`).
    pub const METHOD_UNREGISTER: u32 = 4;

    /// One dynamic command endpoint reference.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    pub struct CommandEndpoint {
        /// The endpoint service name.
        pub service: String,
        /// The endpoint method selector.
        pub method: u32,
    }

    /// One dynamic command registration request.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct RegisterRequest {
        /// The command name (without the leading slash).
        pub name: String,
        /// The one-line description.
        pub description: String,
        /// The optional input hint.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub hint: Option<String>,
        /// The optional per-agent scope (absent = global).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub agent: Option<String>,
        /// The endpoint invoked as `{agent, name, rawInput}` (plus
        /// `attachments` durable blocks when admitted attachments exist).
        pub endpoint: CommandEndpoint,
        /// Whether `command/run` records the raw input as `args`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub record_input: Option<bool>,
        /// Whether attachment blocks are accepted by the endpoint.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub attachments: Option<bool>,
    }
}

/// The `'plan-mode'` service face (owner crate `fr-tools-builtin`; the
/// dsh `ctx.planMode` seam).
///
/// The M1 face declares the seam for the Phase 18 consumers (the
/// `/plan` command and the client carriers); the get/set arms need the
/// agents registry and stay absent (the Q16d archival ruling — a
/// require on this service fails closed).
pub mod plan_mode {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "plan-mode";
    /// Read one agent's logged plan state plus any pending selection
    /// (dsh `PlanModeController.get`; the Phase 18 arm). The selectors
    /// sit in the 1300+ band (the disjoint method-space judgment).
    pub const METHOD_GET: u32 = 1300;
    /// Select whether plan mode should be active (dsh
    /// `PlanModeController.set`; the Phase 18 arm).
    pub const METHOD_SET: u32 = 1301;
    /// Flush one session's pending selection at an accepted pre-step
    /// boundary (the dsh `agent/pre-step` listener's `onBoundary` face;
    /// `{agent}` → `{message: Message | null}`).
    ///
    /// The pre-step waterfall listener lives in `fr-agent-preset` rather
    /// than the plan-mode owner: the owner (`fr-tools-builtin`) provides
    /// the `fs` face, and dougong holds a plugin's instance lock across a
    /// deferred waterfall continuation. A plan-mode listener owned by the
    /// fs provider therefore holds that lock while downstream pre-step
    /// listeners reach `fs` through the token meter or the LLM file
    /// handle projection, closing a `reentrancy_cycle`.
    pub const METHOD_PRE_STEP_BOUNDARY: u32 = 1302;
}

/// The `'system-prompt'` service face (owner crate `fr-system-prompt`).
pub mod system_prompt {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "system-prompt";
    /// Shell metadata echo.
    pub const METHOD_DESCRIBE: u32 = 1;
    /// Assemble the system prompt for one context.
    pub const METHOD_ASSEMBLE: u32 = 2;
    /// Refresh the context providers of one assembly.
    pub const METHOD_REFRESH_CONTEXT: u32 = 3;
    /// Register one static section.
    pub const METHOD_REGISTER_SECTION: u32 = 4;
    /// Register one runtime-context entry.
    pub const METHOD_REGISTER_CONTEXT: u32 = 5;
    /// Register one prompt variable.
    pub const METHOD_REGISTER_VARIABLE: u32 = 6;
    /// Register one tool-schema provider.
    pub const METHOD_REGISTER_TOOLS: u32 = 7;
    /// Unregister one named contribution.
    pub const METHOD_UNREGISTER: u32 = 8;
    /// Compose the instructions payload for one context.
    pub const METHOD_COMPOSE_INSTRUCTIONS: u32 = 9;
    /// Release every section registration owned by one activation
    /// (`{owner}`; the ABI v8 `watch` delivery target).
    pub const METHOD_RELEASE_BY_OWNER: u32 = 10;
    /// Resolve one centrally allocated section placement (`{name}` →
    /// `{order}`); dsh `getSectionOrder`.
    pub const METHOD_GET_SECTION_ORDER: u32 = 11;
}

/// The `'builtin-tools'` service face (owner crate `fr-tools-builtin`).
///
/// The per-artifact method space's shared constants — the wire face
/// other plugins address.
pub mod builtin {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "builtin-tools";
    /// The per-session search-caps write (the preset executor's
    /// `sampleOverCapGlobResults` face).
    ///
    /// Mirrors `fr-tools-builtin::service::METHOD_SEARCH_CAPS` — the
    /// same artifact method space, the wire contract is the number.
    pub const METHOD_SEARCH_CAPS: u32 = 77;
    /// Builds one agent's persistent-shell registration documents (the
    /// preset executor's additive mount face; dsh mounts the
    /// persistent-shell group per preset scope).
    ///
    /// The persistent twins register under the plain `bash`/`pwsh` names,
    /// so the caller installs them as per-session overlay registrations
    /// that shadow the global plain pair for this agent only. Read-only:
    /// the caller owns the tools write, so the require chain never nests
    /// builtin → tools.
    ///
    /// Mirrors `fr-tools-builtin::service::METHOD_PERSISTENT_SHELL_REGISTRATIONS`.
    pub const METHOD_PERSISTENT_SHELL_REGISTRATIONS: u32 = 78;
    /// Registers one fixed-value `FR_*` contributor in the shell-env
    /// registry (the `FR_WEB_URL` consumer face; PRD 19.2 条 78).
    ///
    /// The payload carries `{name, variables: {key: {description}},
    /// values: {key: string}}`; the registry applies the dsh contributor
    /// refusal family.
    pub const METHOD_REGISTER_ENV_CONTRIBUTOR: u32 = 206;
    /// Reads the todo reminder due at one accepted pre-step (the
    /// `fr-agent-preset` deferred pre-step listener's settlement call).
    ///
    /// Mirrors `fr-tools-builtin::service::METHOD_TODO_REMINDER_PRE_STEP`;
    /// the payload is `{agent}` and the reply `{message: object|null}`.
    pub const METHOD_TODO_REMINDER_PRE_STEP: u32 = 930;
    /// The `wait_agent` tool body (dsh `tool-subagent-control/wait-agent.ts`):
    /// the tools pipeline's execute frame `{call}` → the `WireBodyReply`
    /// value `{timedOut}` or a coded error.
    ///
    /// The wait lives in this plugin (not fr-subagent) so its instance
    /// lock does not block the inbox wake path (`send_message` →
    /// subagents → agent): the body polls the `inbox` projection state.
    ///
    /// Mirrors `fr-tools-builtin::service::METHOD_SUBAGENT_WAIT`.
    pub const METHOD_SUBAGENT_WAIT: u32 = 931;
    /// Pushes the Host schedule service's effective delivery limits.
    ///
    /// The payload is `{newSessionIntervalSeconds}` → `{updated: true}`.
    /// The schedule service calls this after its activation grant so
    /// `schedule_create`'s `target` description names the configured
    /// `new`-target spacing (dsh
    /// `targetHelp(ctx.schedule.deliveryLimits())` at registration).
    ///
    /// Mirrors `fr-tools-builtin::service::METHOD_SCHEDULE_LIMITS`.
    pub const METHOD_SCHEDULE_LIMITS: u32 = 932;
}

/// The `'tools'` service face (owner crate `fr-tools`).
pub mod tools {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "tools";
    /// Shell metadata echo.
    pub const METHOD_DESCRIBE: u32 = 0;
    /// Register one policy endpoint on a decision stage (Q101′A).
    pub const METHOD_REGISTER_LISTENER: u32 = 1;
    /// Detach one registered endpoint.
    pub const METHOD_UNREGISTER_LISTENER: u32 = 2;
    /// Classify one call's execution mode.
    pub const METHOD_EXECUTION_MODE: u32 = 3;
    /// Stage 1: mint the execution and run the gate.
    pub const METHOD_PREPARE: u32 = 4;
    /// Stage 2: spawn the dispatch worker.
    pub const METHOD_DISPATCH: u32 = 5;
    /// Pull the settled outcomes.
    pub const METHOD_SETTLED: u32 = 6;
    /// Stage 4 for a settled result.
    pub const METHOD_FINALIZE: u32 = 7;
    /// Stage 4 for a final-result settlement.
    pub const METHOD_FINISH: u32 = 8;
    /// The composite pipeline on the calling thread.
    pub const METHOD_EXECUTE: u32 = 9;
    /// The model-facing schema projection for the current mode.
    pub const METHOD_WIRE_SCHEMAS: u32 = 10;
    /// Abort the caller signal of one in-flight call.
    pub const METHOD_CANCEL: u32 = 11;
    /// Install or clear the wire approval endpoint (Q109-A).
    pub const METHOD_SET_APPROVAL: u32 = 12;
    /// Register one tool whose body rides wire endpoints (16a: the
    /// registration carries inline schema fields and
    /// `{service, method}` endpoints for execute/render/present).
    pub const METHOD_REGISTER: u32 = 13;
    /// Detach one wire-registered tool by id.
    pub const METHOD_UNREGISTER: u32 = 14;
    /// Read-only cancellation probe (`{token}` → `{aborted, timeout_code?}`).
    ///
    /// The fr carrier for a wire-body tool's view of the caller signal (dsh
    /// inspects the in-process `exec.signal` directly); `METHOD_CANCEL`
    /// remains the write path. An unknown or settled token answers
    /// `aborted: false` (the no-op arm of the cancel entry).
    pub const METHOD_ABORT_STATE: u32 = 20;
    /// Release every wire tool registration owned by one activation
    /// (`{owner}`; the ABI v8 `watch` delivery target).
    pub const METHOD_RELEASE_BY_OWNER: u32 = 21;
    /// Restricts (allow/deny) the inherited global layer for one calling
    /// agent (dsh `restrict`; the preset executor's visibility face).
    pub const METHOD_RESTRICT: u32 = 22;
    /// Declares one calling agent's presentation mode (dsh `presentAs`;
    /// the preset executor's ptc face).
    pub const METHOD_PRESENT_AS: u32 = 23;
    /// Captures one model step's declared entries (dsh `ToolStep.capture`;
    /// `{agent?}` → `{step}`).
    pub const METHOD_CAPTURE_STEP: u32 = 24;
    /// Releases one captured model step (`{step}` → `{}`).
    pub const METHOD_RELEASE_STEP: u32 = 25;
    /// Replaces the registered tools one Agent sees (dsh
    /// `AgentToolRegistry.set`; `{agent, names}` → `{}`).
    pub const METHOD_SET_AGENT_TOOLS: u32 = 26;
    /// Reads the tool names visible to one Agent without materializing the
    /// schema projection (`{agent?}` → `{names}`; the guidance section's
    /// visible-name interpolation).
    pub const METHOD_AVAILABLE_NAMES: u32 = 27;
    /// Selects one calling agent's root registry (`{agent, kind, allow?,
    /// replace?}`; dsh `tools.setRoot()`).
    pub const METHOD_SET_ROOT: u32 = 28;

    /// The decision stages accepting endpoint registration (Q101′A); the
    /// serde kebab-case forms are the dsh event names verbatim.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[serde(rename_all = "kebab-case")]
    pub enum WireStage {
        /// The pre-dispatch allow/deny/cancel/ask gate.
        PreExecute,
        /// The around-dispatch wrapper.
        Execute,
        /// The post-dispatch accept/replace/block gate.
        PostExecute,
        /// The durable PTC dispatch-log copy reshape (the dsh
        /// `tools/ptc-dispatch-log`; the Q101′A fourth segment, 2026-11-03
        /// ruling). The invocation point is the `run_code` bridge (Phase
        /// 18, Q96-A) — registration and the chain live here in the
        /// meantime.
        DispatchLog,
    }

    impl WireStage {
        /// The stage name as it appears on the wire.
        #[must_use]
        pub const fn as_str(self) -> &'static str {
            match self {
                Self::PreExecute => "pre-execute",
                Self::Execute => "execute",
                Self::PostExecute => "post-execute",
                Self::DispatchLog => "dispatch-log",
            }
        }
    }

    /// One registered callback endpoint (service + method selector).
    #[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
    pub struct WireEndpoint {
        /// The endpoint service name.
        pub service: String,
        /// The endpoint method selector.
        pub method: u32,
    }

    /// The register-listener request.
    #[derive(Debug, serde::Serialize, serde::Deserialize)]
    pub struct RegisterListenerRequest {
        /// The decision stage the endpoint joins.
        pub stage: WireStage,
        /// Optional tool-name allowlist: empty applies to every tool. The
        /// tools pipeline skips a non-matching listener without a
        /// cross-plugin callback, so a tool-family finalizer (`job_output`,
        /// terminal_*, glob/grep spill) is never invoked for unrelated
        /// tools.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub tools: Vec<String>,
        /// The callback endpoint.
        pub endpoint: WireEndpoint,
    }

    /// The register-listener reply.
    #[derive(Debug, serde::Serialize, serde::Deserialize)]
    pub struct RegisterListenerReply {
        /// The registration id (the unregister key).
        pub id: u64,
    }

    /// The unregister-listener request.
    #[derive(Debug, serde::Serialize, serde::Deserialize)]
    pub struct UnregisterListenerRequest {
        /// The registration id being removed.
        pub id: u64,
    }
}

/// The `'lsp'` service face (owner crate `fr-lsp`; dsh `ctx.lsp`).
///
/// The registry holds provider reservations (id + normalized extension set)
/// keyed by the registering activation (`caller_activation`); queries select
/// a provider by the path's final extension and forward to the provider
/// plugin's own face. `RELEASE_BY_OWNER` is the watcher delivery target
/// (ABI v8 `watch`): the kernel posts `{"owner": <activation id>}` at the
/// registering activation's teardown.
pub mod lsp {
    use serde_json::Value;

    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "lsp";
    /// Face metadata echo.
    pub const METHOD_DESCRIBE: u32 = 0;
    /// `{id, extension_to_language, service}` → `{}` — reserve one provider.
    ///
    /// `service` names the provider plugin's own provided face, which the
    /// registry calls for every routed query. Validation is all-or-nothing
    /// (nothing publishes when any extension conflicts).
    pub const METHOD_REGISTER_PROVIDER: u32 = 1;
    /// `{operation, file_path, position, workspace_root, timeout_ms?, abort_token?}`
    /// → the normalized result document, or `{"error": {"code", "message"}}`.
    pub const METHOD_QUERY: u32 = 2;
    /// `{owner}` → `{}` — release every reservation of one owner activation.
    pub const METHOD_RELEASE_BY_OWNER: u32 = 3;

    /// One of the four semantic queries the `lsp` face carries.
    ///
    /// The operation name crosses three plugin boundaries (the tool parses it
    /// from model arguments, the registry forwards it, the provider turns it
    /// into a protocol request), so the vocabulary lives here — the shared
    /// contract file — rather than being re-spelled in each crate. Every
    /// consumer matches on the enum, which means an unknown operation is
    /// refused at the boundary instead of silently degrading to `hover`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum LspOperation {
        /// Go to the definition of the symbol at the position.
        GoToDefinition,
        /// Find every reference (the declaration always included).
        FindReferences,
        /// Go to the implementation of the symbol at the position.
        GoToImplementation,
        /// Show the hover documentation at the position.
        Hover,
    }

    impl LspOperation {
        /// Every operation, in the order the tool schema lists them.
        pub const ALL: [Self; 4] = [
            Self::GoToDefinition,
            Self::FindReferences,
            Self::GoToImplementation,
            Self::Hover,
        ];

        /// The wire label (the model-facing operation name).
        #[must_use]
        pub const fn label(self) -> &'static str {
            match self {
                Self::GoToDefinition => "goToDefinition",
                Self::FindReferences => "findReferences",
                Self::GoToImplementation => "goToImplementation",
                Self::Hover => "hover",
            }
        }

        /// Parses one wire label; `None` for an unrecognized one.
        #[must_use]
        pub fn from_label(label: &str) -> Option<Self> {
            Self::ALL
                .into_iter()
                .find(|operation| operation.label() == label)
        }

        /// The LSP protocol request method backing this operation.
        #[must_use]
        pub const fn request_method(self) -> &'static str {
            match self {
                Self::GoToDefinition => "textDocument/definition",
                Self::FindReferences => "textDocument/references",
                Self::GoToImplementation => "textDocument/implementation",
                Self::Hover => "textDocument/hover",
            }
        }

        /// The `ServerCapabilities` field that advertises this operation.
        #[must_use]
        pub const fn capability_key(self) -> &'static str {
            match self {
                Self::GoToDefinition => "definitionProvider",
                Self::FindReferences => "referencesProvider",
                Self::GoToImplementation => "implementationProvider",
                Self::Hover => "hoverProvider",
            }
        }

        /// Whether one `ServerCapabilities` document advertises this
        /// operation (a present `true` or options object; `false` and absent
        /// both refuse).
        #[must_use]
        pub fn supports(self, capabilities: &Value) -> bool {
            match capabilities.get(self.capability_key()) {
                None => false,
                Some(Value::Bool(flag)) => *flag,
                Some(_) => true,
            }
        }
    }

    /// The refusals of one query request (dsh `LspQueryRequest`).
    ///
    /// Both the registry face and the provider face are reachable directly
    /// by any holder of a grant, so each validates the same required fields
    /// before any I/O. The checks live beside the vocabulary they accept so
    /// the two faces cannot drift apart.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct QueryRefusal {
        /// Stable refusal code (`LSP_BAD_REQUEST`).
        pub code: &'static str,
        /// The refusal text.
        pub message: String,
    }

    impl QueryRefusal {
        fn bad_request(message: impl Into<String>) -> Self {
            Self {
                code: "LSP_BAD_REQUEST",
                message: message.into(),
            }
        }
    }

    /// A validated query request: the operation, the path, and the
    /// zero-based position.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct QueryFields {
        /// The selected operation.
        pub operation: LspOperation,
        /// The source file to query.
        pub file_path: String,
        /// The zero-based line.
        pub line: i64,
        /// The zero-based UTF-16 character.
        pub character: i64,
        /// The caller-supplied workspace root.
        pub workspace_root: String,
    }

    /// Validates the fields every LSP query needs.
    ///
    /// # Errors
    ///
    /// [`QueryRefusal`] `LSP_BAD_REQUEST` naming the first offending field.
    pub fn validate_query(request: &Value) -> Result<QueryFields, QueryRefusal> {
        let operation = request
            .get("operation")
            .and_then(Value::as_str)
            .ok_or_else(|| QueryRefusal::bad_request("operation must be a string"))?;
        let operation = LspOperation::from_label(operation).ok_or_else(|| {
            QueryRefusal::bad_request(format!(
                "operation must be one of {}",
                LspOperation::ALL.map(LspOperation::label).join(", ")
            ))
        })?;
        let file_path = non_empty_string(request.get("file_path"), "file_path")?;
        let position = request
            .get("position")
            .ok_or_else(|| QueryRefusal::bad_request("position must be an object"))?;
        let line = non_negative(position.get("line"), "position.line")?;
        let character = non_negative(position.get("character"), "position.character")?;
        let workspace_root = non_empty_string(request.get("workspace_root"), "workspace_root")?;
        Ok(QueryFields {
            operation,
            file_path,
            line,
            character,
            workspace_root,
        })
    }

    fn non_empty_string(value: Option<&Value>, field: &str) -> Result<String, QueryRefusal> {
        let text = value
            .and_then(Value::as_str)
            .ok_or_else(|| QueryRefusal::bad_request(format!("{field} must be a string")))?;
        if text.trim().is_empty() {
            return Err(QueryRefusal::bad_request(format!(
                "{field} must be a non-empty string"
            )));
        }
        Ok(text.to_owned())
    }

    fn non_negative(value: Option<&Value>, field: &str) -> Result<i64, QueryRefusal> {
        match value.and_then(Value::as_i64) {
            Some(number) if number >= 0 => Ok(number),
            _ => Err(QueryRefusal::bad_request(format!(
                "{field} must be a non-negative integer"
            ))),
        }
    }
}

/// The `'lsp-stdio'` provider face (owner crate `fr-lsp-stdio`).
///
/// The registry forwards one routed query here; the plugin owns the process
/// pool and the transient document lifecycle.
pub mod lsp_stdio {
    /// The provided service name the registry routes to.
    pub const SERVICE_NAME: &str = "lsp-stdio";
    /// Face metadata echo.
    pub const METHOD_DESCRIBE: u32 = 0;
    /// `{provider, operation, file_path, position, workspace_root,
    /// language_id, timeout_ms?, abort_token?}` → the normalized result
    /// document, or `{"error": {"code", "message"}}`.
    pub const METHOD_QUERY: u32 = 1;
}

/// The `'agent-default-model'` service face (owner crate
/// `fr-agent-default-model`).
///
/// The default model selection every Agent entry point reads when it creates
/// or resumes an Agent without a session-specific selection (the dsh
/// `agentDefaultModel`, `packages/core/agent-default-model/src/index.ts`).
/// The value is supplied by the row's configuration (`provider` / `model` /
/// `reasoning-effort`), which the dsh base bundle also pins
/// (`packages/bundle/base/cordis.patch.yml`).
pub mod agent_default_model {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "agent-default-model";
    /// Face metadata echo (`{name, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// `{}` → `{provider, model, reasoningEffort?}` — the current default
    /// selection (the dsh `currentSelection`). The effort key is absent when
    /// the row declares none (the dsh conditional spread).
    ///
    /// Read-only on purpose: the service carries no dependency edge, so it
    /// activates in every entry bundle. The dsh `saveSelection` (a profile
    /// write through `configEditor`) has no editor here; fr records that
    /// write path as structurally absent (PRD 19.2; the same absence the
    /// headless spec already declares) instead of inventing a settings
    /// dependency that four of the five bundles do not compose.
    pub const METHOD_CURRENT_SELECTION: u32 = 1;
}

/// The `'working-directory'` service face (owner crate
/// `fr-working-directory`).
///
/// The face is consumed by the tool plugins' ensure/set seams, the
/// subagent manager, and the SDK entry; the vocabulary lives here (the
/// cross-plugin contract single file) so a consumer never links the
/// owner plugin's rlib — that rlib carries the dylib export table, and
/// a release link can extract the export codegen unit through a shared
/// generic instantiation (the duplicate-symbol finding, 2026-11-14).
pub mod working_directory {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "working-directory";
    /// Face metadata echo (`{plugin, service, methods}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// `{agent}` → `{cwd}` — the committed directory without filesystem
    /// I/O (dsh `get`).
    pub const METHOD_GET: u32 = 1;
    /// `{agent, path, token?}` → `{cwd}` — the changed directory (dsh
    /// `set`; an optional tool token probes cancellation before commit).
    pub const METHOD_SET: u32 = 2;
    /// `{agent, token?}` → `{cwd}` — the validated or recovered directory
    /// (dsh `ensure`; an optional tool token probes cancellation before
    /// commit).
    pub const METHOD_ENSURE: u32 = 3;
    /// `{agent}` → `{host: {id, cwd} | null}` — the execution host the
    /// Session's last `workspace-root/change` selected (dsh `host`; null
    /// while the local host is selected).
    pub const METHOD_HOST: u32 = 4;
    /// `{agent, host: {id, cwd} | null, token?}` → `{}` — select the
    /// execution host for the Session's following tool calls (dsh
    /// `setHost`; records `workspace-root/change` with the current cwd).
    pub const METHOD_SET_HOST: u32 = 5;
    /// The relay's fold selector for the `workingDirectory` projection
    /// (the fr carrier numbering carries over from the 16f registration
    /// face).
    pub const METHOD_FOLD: u32 = 900;
    /// The prompt registry's context-text selector (the fr carrier for
    /// the dsh `systemPrompt.context` text plus its assemble prepend
    /// listener).
    pub const METHOD_CONTEXT_TEXT: u32 = 906;
    /// The `workingDirectory` projection's wire view (`{state}` →
    /// `{value}`; dsh `view: state => state`).
    pub const METHOD_VIEW: u32 = 907;
}

/// The `'worktrees'` service face (owner crate `fr-worktree`; dsh
/// `ctx.worktrees` — the `@deepseek-ai/dsh-experimental-worktree` service).
///
/// The face creates a fresh branch and checkout at a pinned local
/// revision, then publishes the new checkout as the calling session's
/// working directory. The fr carrier adds two optional request fields
/// the dsh in-process face receives directly: `token` names the calling
/// tool execution so the service can probe cancellation through the
/// tools `abort-state` selector (the fr abort carrier), and `tool_call`
/// binds spawned subprocesses to the fr-tools abort watcher's
/// kill-by-tool-call sweep.
pub mod worktrees {
    use serde::{Deserialize, Serialize};

    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "worktrees";
    /// Face metadata echo (`{plugin, service, methods}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// `{agent, request?, token?, tool_call?}` → the created checkout
    /// record `{path, branch, baseCommit, repositoryRoot}` (dsh
    /// `WorktreeService.create`).
    pub const METHOD_CREATE: u32 = 1;
    /// `{agent, request: {name}, token?, tool_call?}` → the entered
    /// checkout record `{path, branch?, repositoryRoot}` (dsh
    /// `WorktreeService.enter`).
    pub const METHOD_ENTER: u32 = 2;
    /// `{agent, token?, tool_call?}` → the left checkout record
    /// `{path, branch?, baseCommit?, repositoryRoot}` (dsh
    /// `WorktreeService.exit`).
    pub const METHOD_EXIT: u32 = 3;
    /// `{sessionId, revision?}` → `{cleanup: {revision, status} | null}`.
    ///
    /// Reads one archive cleanup attempt (dsh `WorktreeService.cleanupOf`;
    /// missing revision reads at once, a given revision waits for that
    /// attempt to settle). Status words: `scheduled` / `retained` /
    /// `removed` / `failed`.
    pub const METHOD_CLEANUP_OF: u32 = 4;

    /// The `CreateWorktreeRequest` wire shape (dsh
    /// `packages/experimental/worktree/src/types.ts`).
    #[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
    pub struct CreateWorktreeRequest {
        /// New branch name, also used as the relative checkout directory;
        /// omission generates a name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub name: Option<String>,
        /// Local revision to resolve before creation; omission selects
        /// `HEAD`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub from: Option<String>,
    }

    /// The `CreatedWorktree` wire shape (dsh
    /// `packages/experimental/worktree/src/types.ts`).
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct CreatedWorktree {
        /// Canonical absolute checkout directory.
        pub path: String,
        /// Newly created branch name.
        pub branch: String,
        /// Resolved commit object name.
        #[serde(rename = "baseCommit")]
        pub base_commit: String,
        /// Canonical root of the source checkout.
        #[serde(rename = "repositoryRoot")]
        pub repository_root: String,
    }

    /// The `EnterWorktreeRequest` wire shape: the checkout directory
    /// relative to the pool.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct EnterWorktreeRequest {
        /// Checkout directory relative to the pool.
        pub name: String,
    }

    /// The `EnteredWorktree` wire shape (dsh
    /// `packages/experimental/worktree/src/types.ts`).
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct EnteredWorktree {
        /// Canonical absolute checkout directory.
        pub path: String,
        /// Branch checked out there at entry; absent on a detached HEAD.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub branch: Option<String>,
        /// Canonical root of the checkout whose pool holds the worktree.
        #[serde(rename = "repositoryRoot")]
        pub repository_root: String,
    }

    /// The checkout record `exit` reports: a creation (with
    /// `baseCommit`) or an entry.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct ExitedWorktree {
        /// Canonical absolute checkout directory.
        pub path: String,
        /// Branch checked out there; absent on a detached HEAD.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub branch: Option<String>,
        /// Resolved commit object name of a creation.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            rename = "baseCommit"
        )]
        pub base_commit: Option<String>,
        /// Canonical root of the source checkout.
        #[serde(rename = "repositoryRoot")]
        pub repository_root: String,
    }
}

/// The `'hooks-claude-code'` service face (owner crate `fr-hooks-claude-code`).
///
/// The dsh hooks bridge is an in-process plugin registering listeners on the
/// tools extension points. The fr carrier exposes the two tools decision
/// callbacks as a service face so the tools fabric can call back across the
/// dynamic channel (the per-artifact callback-endpoint pattern).
pub mod hooks_claude_code {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "hooks-claude-code";
    /// Face metadata echo.
    pub const METHOD_DESCRIBE: u32 = 0;
    /// Tools pre-execute enter/exit leg callback (CPS frame).
    pub const METHOD_PRE_EXECUTE: u32 = 1;
    /// Tools post-execute enter/exit leg callback (CPS frame).
    pub const METHOD_POST_EXECUTE: u32 = 2;
}

/// The `'hooks-codex'` service face (owner crate `fr-hooks-codex`).
///
/// The Codex bridge twin of [`hooks_claude_code`]: same tools callback
/// endpoint surface under its own provided service name.
pub mod hooks_codex {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "hooks-codex";
    /// Face metadata echo.
    pub const METHOD_DESCRIBE: u32 = 0;
    /// Tools pre-execute enter/exit leg callback (CPS frame).
    pub const METHOD_PRE_EXECUTE: u32 = 1;
    /// Tools post-execute enter/exit leg callback (CPS frame).
    pub const METHOD_POST_EXECUTE: u32 = 2;
}

/// The `'webhookRuntime'` service face (owner crate `fr-webhook`; dsh
/// `packages/experimental/webhook`).
///
/// dsh registers trusted in-process callbacks directly. fr crosses a dylib
/// boundary, so a rule names its callback as a plugin endpoint:
/// `register` takes `{id, kind, run: {service, method}}`; the runtime worker
/// calls that endpoint with `{"delivery": <VerifiedWebhookDelivery>}` and the
/// endpoint replies with `null` or a `WebhookSessionRequest`.
pub mod webhook_runtime {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "webhookRuntime";
    /// Face metadata echo (`{name, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// Registers one rule (`{id, kind, run: Endpoint}` → `{}`).
    pub const METHOD_REGISTER: u32 = 1;
    /// Dispatches one verified delivery (`{delivery}` → `{}`; returns before
    /// rule callbacks settle).
    pub const METHOD_DISPATCH: u32 = 2;
    /// Releases every rule owned by one disposed activation (`{owner}` → `{}`;
    /// the kernel watch delivery target and the fr effect-disposer carrier).
    pub const METHOD_RELEASE_BY_OWNER: u32 = 3;
}

/// The `'webhook-github'` service face (owner crate `fr-webhook-github`;
/// dsh `packages/experimental/webhook-github`).
///
/// The plugin registers its handler endpoint with `webServer` and serves the
/// signed GitHub HTTP contract on the provided face.
pub mod webhook_github {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "webhook-github";
    /// Face metadata echo (`{name, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// Serves one `RouteRequest` → one `RouteReply` (`webServer` route handler).
    pub const METHOD_HANDLE: u32 = 1;
}

/// The `'approval'` service face (owner crate `fr-approval`).
pub mod approval {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "approval";
    /// Shell metadata echo.
    pub const METHOD_DESCRIBE: u32 = 0;
    /// One turn-enclosed approval ask.
    ///
    /// The request carries `agent`, `tool_name`, optional `call_id`,
    /// `reason`, the additive `subject` (the evaluated command/operation
    /// text the prompt and the session allowlist key use), and
    /// `display_reason`; the answerer endpoint receives the same fields
    /// and answers `{answer}`.
    pub const METHOD_REQUEST: u32 = 1;
    /// The live policy switch with its user notice.
    pub const METHOD_SET_POLICY: u32 = 2;
    /// The session override fold without defaults.
    pub const METHOD_OVERRIDE_OF: u32 = 3;
    /// Append one answerer endpoint to the chain (Q108-A).
    pub const METHOD_REGISTER_ANSWERER: u32 = 4;
    /// Remove one answerer by token.
    pub const METHOD_UNREGISTER_ANSWERER: u32 = 5;
    /// The `approval:policy` runtime-context endpoint.
    pub const METHOD_CONTEXT_TEXT: u32 = 6;
}
