//! Cross-plugin service-face contracts.
//!
//! Every dougong service name and method selector plugins call across
//! the dynamic channel (PRD 4.4: the shared wire shapes live in this
//! pure serde library, each artifact linking its own copy).
//!
//! Batch 2a placement judgment: plugin crates' shells export one
//! `DOUGONG_PLUGIN_EXPORTS` symbol each, and a test binary linking two
//! plugin rlibs collides on it at link time — so consumers share the
//! face constants through this shell-free library instead of importing
//! them from the owning crates' modules. Every owning crate pins its
//! local selectors against this table in its own tests (the safe
//! direction: one plugin crate plus this library, never two plugin
//! crates in one link).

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
    /// Adopts one persisted session and spawns its driver over the
    /// restored log (the dsh `agents.resume`).
    ///
    /// `{sessionId, provider?, model?, reasoningEffort?, maxTokens?}` →
    /// `{sessionId}`; the route fields are the same `agentOptions`
    /// projection (Q9A).
    pub const METHOD_RESUME: u32 = 11;
    /// `{sessionId}` → `{live}` — liveness probe; never creates the
    /// session mailbox (the dsh `agents.get` liveness read).
    pub const METHOD_LIVE: u32 = 12;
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
    /// one live selection to the session's future turns.
    ///
    /// This is the M3 ACP `session/set_config_option` face. Absent fields
    /// stay unchanged; a concurrent option change lands on the next turn,
    /// while the current turn keeps its admitted pin.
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
    /// `{handle, stream, from, timeout_ms}` → `{read, sealed}` — one
    /// bounded read slice.
    ///
    /// Parks until the stream grows past `from` or the collector seals
    /// (process exit), then answers the read and the sealed flag. This is
    /// the M3 ACP client's line pump (no polling).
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
    /// (`{ref}` → `{text}`; the dsh `fileRequestText`).
    ///
    /// The face resolves the same execution-world chain the dispatch
    /// projection uses (`fileReadPath`: attachments `fileHostPath` then
    /// the fs face's `processPathFromHostPath`), so the answer is the
    /// resolved arm whenever that chain succeeds and the no-path arm
    /// otherwise — the meter prices the text the requests actually carry.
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
    /// The session-id env var the spawned browser terminal carries (the
    /// dsh `DSH_SESSION_ID` face; FR-prefixed per the naming rules).
    pub const SESSION_ENV_VAR: &str = "FR_SESSION_ID";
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

/// The shared kernel-event name table.
///
/// Event names are protocol vocabulary every listener-side artifact
/// decodes against, so the names live beside the service faces (the
/// batch-2a placement judgment) instead of inside the producing crates.
/// Payload shapes stay producer-side (the loop's `agent_events` module
/// and fr-session's shell mirror); consumers pin the same wire shapes
/// with their own mirror structs and tests.
pub mod events {
    /// Waterfall: one proposed step boundary (the dsh `agent/pre-step`).
    pub const EVENT_PRE_STEP: &str = "agent/pre-step";
    /// Waterfall: one failed attempt's retry ruling (the dsh
    /// `agent/request-error`).
    pub const EVENT_REQUEST_ERROR: &str = "agent/request-error";
    /// Emit: the loop's status flipped (decision 46 face).
    pub const EVENT_STATUS: &str = "agent/status";
    /// Emit: one session event landed (the dsh `session/event`; the
    /// fr-session store feed's kernel mirror).
    pub const EVENT_SESSION: &str = "session/event";
    /// The legacy slim `session/event` mirror name (kept for wire vocabulary
    /// compatibility; the host now routes targeted session-event faces).
    pub const EVENT_SESSION_SUMMARY: &str = "session/event-summary";
    /// Targeted session-event routing: the projection cache's minimal
    /// per-event count/turn-end feed (every durable event, identity only).
    pub const EVENT_SESSION_COUNT: &str = "session/event-count";
    /// Targeted session-event routing: the full event row for the
    /// tools-builtin pushed projection cells (only the event kinds its four
    /// folds consume, plus turn edges).
    pub const EVENT_SESSION_PROJECTION: &str = "session/event-projection";
    /// Targeted session-event routing: the full event row for the
    /// session-title listener (`user/message`, `request/header` only).
    pub const EVENT_SESSION_TITLE: &str = "session/event-title";
    /// Targeted session-event routing: the minimal turn-edge row
    /// (`type` + `data.turn`) for the workspace-changes recorder.
    pub const EVENT_SESSION_TURN: &str = "session/event-turn";
    /// Targeted session-event routing: the minimal assistant/message row
    /// for the compaction overflow bookkeeping.
    pub const EVENT_SESSION_ASSISTANT: &str = "session/event-assistant";
    /// Targeted session-event routing: the minimal `sandbox/mode` row
    /// (type + mode) for the ptc observer.
    pub const EVENT_SESSION_SANDBOX: &str = "session/event-sandbox";
    /// Serial: one agent was entered and is ready for per-agent
    /// initialization (the dsh `agent/created`; the fr wire names the
    /// session and lifecycle source instead of the live agent object).
    ///
    /// The payload carries `{sessionId, source}` where `source` is
    /// `"startup"` for creates and `"resume"` for persisted restores.
    pub const EVENT_AGENT_CREATED: &str = "agent/created";
    /// Serial: a turn is about to close (the dsh `agent/turn-stopping`; the
    /// payload carries `{sessionId, turn}`). Listeners may steer through the
    /// `agent` service before the loop re-checks its inbox.
    pub const EVENT_TURN_STOPPING: &str = "agent/turn-stopping";
    /// Emit: one session was created (the fr-session store feed's
    /// `created` edge; the per-session projection-cell reset point).
    pub const EVENT_SESSION_CREATED: &str = "session/created";
    /// Waterfall: a summary failed and recovery may durably repair it
    /// (the dsh `compaction/summary-error`; the compaction plugin
    /// dispatches it, the image-offload plugin answers it).
    pub const EVENT_SUMMARY_ERROR: &str = "compaction/summary-error";
    /// Emit: one driver-boundary failure, preserved for consumer
    /// containment (the dsh `agent/error`; `throwError` 1:1).
    ///
    /// The payload carries `{sessionId, turn, step, error, seq}` and the
    /// failure stays live until a later terminal event cures it.
    pub const EVENT_AGENT_ERROR: &str = "agent/error";
    /// Emit: a declarative agent entry failed before it could publish a
    /// live agent (the dsh `agent-loop/config-start-failed`).
    ///
    /// Consumers that buffer work for the configured identity use this
    /// transient signal to reject that work instead of waiting forever.
    /// The payload carries `{sessionId, error}`; normal factory teardown
    /// suppresses the report.
    pub const EVENT_AGENT_LOOP_CONFIG_START_FAILED: &str = "agent-loop/config-start-failed";
    /// Emit: one credential reference's stored value changed (the dsh
    /// `credentials/reference-updated`; the payload is the ref string).
    pub const EVENT_CREDENTIALS_REFERENCE_UPDATED: &str = "credentials/reference-updated";
    /// Emit: one credential record changed (the dsh
    /// `credentials/record-updated`; the payload is the `<scope>/<id>` key
    /// string).
    pub const EVENT_CREDENTIALS_RECORD_UPDATED: &str = "credentials/record-updated";
    /// Emit: one user-source message was admitted into a step batch (the
    /// Q102′A interjection mirror; fr-additive — the dsh face is the
    /// `agent/pre-step` reset predicate, observed in-process).
    ///
    /// The payload carries `{"agent": <session id>}` (the guard
    /// consumers key their reset chains on it).
    pub const EVENT_USER_ADMITTED: &str = "agent/user-admitted";
    /// Emit: the command registry changed (the dsh payload-free
    /// `commands/change` notification; registration and removal).
    pub const EVENT_COMMANDS_CHANGE: &str = "commands/change";
    /// Emit: one command settled for its submitting client (the dsh
    /// client-local `command/executed` acknowledgement; fr carries it
    /// over the kernel bus with the submitting session id).
    pub const EVENT_COMMAND_EXECUTED: &str = "command/executed";
}

/// The forwarded Remote event whitelist (dsh `API_REMOTE_FORWARDED_EVENTS`,
/// `packages/api/remotes/src/remote-events.ts`; appendix v3 §6.4/§11.8).
///
/// The one home of the events the `$events` bridge forwards. Each entry names
/// the event, whether it is an `emit` notification or a scoped `waterfall`
/// request, where (if anywhere) its payload carries a session identity for the
/// access decision, and this build's provisioning status. `fr-web-api` listens
/// exactly the `EventMode::Emit` entries whose `EventProvision` is not
/// `dead`/`excluded`; DSH's two waterfall entries are forwarded through the
/// answerer bridge. An entry whose payload names a session declares that
/// resource; every other entry is judged against the `global` resource (a
/// notification with no reader reaches a non-owner only when `global` is
/// allowed). The table is byte-for-byte aligned to the dsh source by an equality
/// pin; adding or renaming an entry here without the dsh file is a defect.
pub mod forwarded_events {
    /// The forwarded-event dispatch mode (dsh `mode`).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum EventMode {
        /// A broadcast notification (access-filtered per receiving principal).
        Emit,
        /// A scoped request answered by one owner generation.
        Waterfall,
    }

    /// Where one forwarded event's payload carries its session identity.
    ///
    /// The dsh `resources: {session: reader}` declaration: only the
    /// `api-session` notifications declare a session resource; every other
    /// entry is `global`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum SessionArg {
        /// The session id is the first argument (dsh `(sessionId) => sessionId`).
        First,
        /// The session id lives on the first argument's `sessionId` field (dsh
        /// `(summary) => summary.sessionId`).
        SummaryField,
    }

    /// This build's provisioning status for one entry (appendix v3 §11.8).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum EventProvision {
        /// A live host emitter already exists; forward it as-is.
        Live,
        /// `fr-web-api` starts emitting this notification (this slice).
        NewEmit,
        /// A source that does not exist yet in fr (dead source); not listened.
        Dead,
        /// Excluded by PRD 19.1 (plugin market); never listened.
        Excluded,
    }

    /// One whitelist entry.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct ForwardedEvent {
        /// The event name (verbatim dsh).
        pub event: &'static str,
        /// Its dispatch mode.
        pub mode: EventMode,
        /// The declared session-resource location, or `None` for `global`.
        pub session_arg: Option<SessionArg>,
        /// This build's provisioning status.
        pub provision: EventProvision,
    }

    /// One const constructor so the table reads as rows.
    const fn entry(
        event: &'static str,
        mode: EventMode,
        session_arg: Option<SessionArg>,
        provision: EventProvision,
    ) -> ForwardedEvent {
        ForwardedEvent {
            event,
            mode,
            session_arg,
            provision,
        }
    }

    /// The dsh `API_REMOTE_FORWARDED_EVENTS` table (28 entries: 2 waterfall + 26
    /// emit; appendix v3 §11.8).
    pub const FORWARDED_EVENTS: &[ForwardedEvent] = &[
        entry(
            "agent-preset/selected",
            EventMode::Emit,
            None,
            EventProvision::Live,
        ),
        entry(
            "approval/request",
            EventMode::Waterfall,
            None,
            EventProvision::Live,
        ),
        entry(
            "api-session/activity",
            EventMode::Emit,
            Some(SessionArg::First),
            EventProvision::NewEmit,
        ),
        entry(
            "api-session/added",
            EventMode::Emit,
            Some(SessionArg::SummaryField),
            EventProvision::NewEmit,
        ),
        entry(
            "api-session/error",
            EventMode::Emit,
            Some(SessionArg::First),
            EventProvision::NewEmit,
        ),
        entry(
            "api-session/removed",
            EventMode::Emit,
            Some(SessionArg::First),
            EventProvision::NewEmit,
        ),
        entry(
            "api-session/status",
            EventMode::Emit,
            Some(SessionArg::First),
            EventProvision::NewEmit,
        ),
        entry(
            "commands/change",
            EventMode::Emit,
            None,
            EventProvision::Live,
        ),
        entry(
            "deepseek-account/session-expired",
            EventMode::Emit,
            None,
            EventProvision::Dead,
        ),
        entry(
            "deepseek-account/model-sign-in-required",
            EventMode::Emit,
            None,
            EventProvision::Dead,
        ),
        entry(
            "credentials/record-updated",
            EventMode::Emit,
            None,
            EventProvision::Live,
        ),
        entry(
            "credentials/reference-updated",
            EventMode::Emit,
            None,
            EventProvision::Live,
        ),
        entry(
            "goal/activation-changed",
            EventMode::Emit,
            None,
            EventProvision::Live,
        ),
        entry(
            "cordis/request-run",
            EventMode::Emit,
            None,
            EventProvision::Dead,
        ),
        entry(
            "cordis/request-run-resolved",
            EventMode::Emit,
            None,
            EventProvision::Dead,
        ),
        entry(
            "cordis/dynamic-package",
            EventMode::Emit,
            None,
            EventProvision::Dead,
        ),
        entry(
            "cordis/dynamic-retract",
            EventMode::Emit,
            None,
            EventProvision::Dead,
        ),
        entry(
            "cordis/inspect-query",
            EventMode::Emit,
            None,
            EventProvision::Dead,
        ),
        entry(
            "cordis/inspect-query-resolved",
            EventMode::Emit,
            None,
            EventProvision::Dead,
        ),
        entry(
            "llm/adapters-updated",
            EventMode::Emit,
            None,
            EventProvision::NewEmit,
        ),
        entry(
            "permission-presets/catalog-changed",
            EventMode::Emit,
            None,
            EventProvision::Dead,
        ),
        entry(
            "plugin-manager/changed",
            EventMode::Emit,
            None,
            EventProvision::Dead,
        ),
        entry(
            "plugin-manager/install-log",
            EventMode::Emit,
            None,
            EventProvision::Dead,
        ),
        entry(
            "plugin-manager/install-state",
            EventMode::Emit,
            None,
            EventProvision::Dead,
        ),
        entry(
            "plugin-market/changed",
            EventMode::Emit,
            None,
            EventProvision::Excluded,
        ),
        entry(
            "settings/document-updated",
            EventMode::Emit,
            None,
            EventProvision::NewEmit,
        ),
        entry(
            "schedule/changed",
            EventMode::Emit,
            None,
            EventProvision::Live,
        ),
        entry(
            "user-questions/request",
            EventMode::Waterfall,
            None,
            EventProvision::Live,
        ),
    ];

    impl EventProvision {
        /// Whether the event source listens for and forwards this entry as an
        /// `emit` broadcast. A `waterfall` entry is never an emit (it is bridged
        /// by the answerer), so only live/new-emit **emit** rows qualify.
        #[must_use]
        pub const fn is_forwarded_emit(self, mode: EventMode) -> bool {
            matches!(mode, EventMode::Emit) && matches!(self, Self::Live | Self::NewEmit)
        }
    }

    /// Looks up one entry by event name.
    #[must_use]
    pub fn lookup(event: &str) -> Option<&'static ForwardedEvent> {
        FORWARDED_EVENTS.iter().find(|row| row.event == event)
    }
}

/// The `'subagents'` service face (owner crate `fr-subagent`; the dsh
/// `ctx.subagents` seam: named-provider registry, the continuation
/// manager, and the six model-facing tool arms).
pub mod subagents {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "subagents";
    /// Shell metadata echo.
    pub const METHOD_DESCRIBE: u32 = 0;
    /// Start one managed child (`{provider, label, childId?, request, delivery}`
    /// → `{childId, messageId?}`; the dsh `startActivation`).
    pub const METHOD_START: u32 = 1;
    /// Interrupt one live child (`{targetSessionId, authority}` →
    /// `{accepted: true}`; the dsh `interrupt`).
    pub const METHOD_INTERRUPT: u32 = 2;
    /// Steer one adjacent-Agent message (`{sender, targetId, content}` →
    /// `{messageId}`; the dsh `sendMessage`).
    pub const METHOD_SEND: u32 = 3;
    /// The headless runner's non-blocking descendant join probe
    /// (`{sessionId}` → `{progressing}`; decision 46: no blocking
    /// require waits for idle over the wire).
    pub const METHOD_WAIT_FOR_CHILDREN: u32 = 4;
    /// Read the durable direct-child catalog (`{parentSessionId}` →
    /// `{entries}`; the dsh `listChildren`).
    pub const METHOD_LIST_CHILDREN: u32 = 5;
    /// Recursively list reachable catalogs (`{rootSessionId}` →
    /// `{entries}`; the dsh `listDescendants`).
    pub const METHOD_LIST_DESCENDANTS: u32 = 6;
    /// The `subagent` tool body (the dsh tool-subagent execute).
    pub const METHOD_SUBAGENT_TOOL_EXECUTE: u32 = 10;
    /// The `subagent` tool render.
    pub const METHOD_SUBAGENT_TOOL_RENDER: u32 = 11;
    /// The `subagent_fork` tool body.
    pub const METHOD_SUBAGENT_FORK_TOOL_EXECUTE: u32 = 12;
    /// The `subagent_fork` tool render.
    pub const METHOD_SUBAGENT_FORK_TOOL_RENDER: u32 = 13;
    /// The `send_message` tool body.
    pub const METHOD_SEND_MESSAGE_TOOL_EXECUTE: u32 = 14;
    /// The `send_message` tool render.
    pub const METHOD_SEND_MESSAGE_TOOL_RENDER: u32 = 15;
    /// The `interrupt_agent` tool body.
    pub const METHOD_INTERRUPT_TOOL_EXECUTE: u32 = 16;
    /// The `interrupt_agent` tool render.
    pub const METHOD_INTERRUPT_TOOL_RENDER: u32 = 17;
    /// The `list_agents` tool body.
    pub const METHOD_LIST_AGENTS_TOOL_EXECUTE: u32 = 18;
    /// The `list_agents` tool render.
    pub const METHOD_LIST_AGENTS_TOOL_RENDER: u32 = 19;
    /// The `list_subagent_models` tool body.
    pub const METHOD_LIST_SUBAGENT_MODELS_TOOL_EXECUTE: u32 = 20;
    /// The `list_subagent_models` tool render.
    pub const METHOD_LIST_SUBAGENT_MODELS_TOOL_RENDER: u32 = 21;
    /// The `subagentCatalog` projection fold relay (the chunked-list
    /// fold over the parent's `subagent/catalog` events).
    pub const METHOD_FOLD_CATALOG: u32 = 900;
    /// The `subagentTiming` projection fold relay.
    pub const METHOD_FOLD_TIMING: u32 = 901;
    /// The `subagent` identity projection fold relay.
    pub const METHOD_FOLD_IDENTITY: u32 = 902;
    /// The `agentPreset` projection fold relay (the cold-resume
    /// restoration requirement; fr-subagent owns the fold in M1).
    pub const METHOD_FOLD_AGENT_PRESET: u32 = 903;
    /// The `subagentCatalog` projection's wire view (`{state}` →
    /// `{value}`): the chunked-list state materialized to its direct-child
    /// rows (dsh `subagentCatalogEntries`).
    pub const METHOD_VIEW_CATALOG: u32 = 921;
    /// The `subagentTiming` projection's wire view (the state's three
    /// published fields; the pending-start and descriptor-seen host keys
    /// stay behind).
    pub const METHOD_VIEW_TIMING: u32 = 922;
    /// The `subagent` identity projection's wire view (`state.identity ??
    /// null`).
    pub const METHOD_VIEW_IDENTITY: u32 = 923;
    /// The `agentPreset` projection's wire view (`view: state => state`).
    pub const METHOD_VIEW_AGENT_PRESET: u32 = 924;
    /// The `tool:subagent:depth` context text provider (dynamic per
    /// agent: the verbatim cap wording only at max depth).
    pub const METHOD_CONTEXT_DEPTH_TEXT: u32 = 906;
    /// The `subagent:delegation` context text provider (the verbatim
    /// delegated-scope statement for child sessions only).
    pub const METHOD_CONTEXT_DELEGATION_TEXT: u32 = 907;
    /// The `tool:structured_output` section text provider (the verbatim
    /// instruction for structured-output children only).
    pub const METHOD_SECTION_STRUCTURED_TEXT: u32 = 908;
    /// The `tool:subagent` section text provider (the verbatim
    /// delegation guidance while the pair is visible).
    pub const METHOD_SECTION_DELEGATION_TEXT: u32 = 910;
    /// The scoped `structured_output` tool body (the dsh
    /// `attachStructuredRuntime` capture tool registered into the child's
    /// own tool layer).
    pub const METHOD_STRUCTURED_OUTPUT_TOOL_EXECUTE: u32 = 25;
    /// The scoped `structured_output` tool render (the recorded-output
    /// text block).
    pub const METHOD_STRUCTURED_OUTPUT_TOOL_RENDER: u32 = 26;
    /// `{name, capabilities, inheritsParentContext, service}` → `{}` —
    /// register one out-of-process provider (the M3 ACP bridge); the
    /// service names the provider plugin's own face.
    pub const METHOD_REGISTER_EXTERNAL: u32 = 7;
    /// `{sessionIds: [...]}` → `{}` — dispose every descendant of the
    /// given roots child-first (the M3 ACP `session/close` drain).
    pub const METHOD_DRAIN_DESCENDANTS: u32 = 8;
    /// `{provider}` → `{exists: bool}` — whether a named provider is
    /// registered (the dsh `getProvider(name) !== undefined` probe the
    /// workflow engine runs before publishing a run).
    pub const METHOD_PROVIDER_EXISTS: u32 = 22;
    /// Reads a caller-delivery activation's terminal result (`{childId}`).
    ///
    /// Answers `{status:"pending"}` or `{status:"done", result}` without
    /// blocking (the dsh activation result promise over the wire).
    pub const METHOD_ACTIVATION_RESULT: u32 = 23;
    /// `{childId}` → `{}` — dispose one activation exactly (the dsh
    /// `activation.dispose()`), cancelling and releasing its residency.
    pub const METHOD_ACTIVATION_DISPOSE: u32 = 24;
}

/// The external subagent provider face (the M3 ACP bridge's own
/// service): the provider plugin serves these selectors and emits the
/// settle event when one of its runs finishes.
pub mod subagent_external {
    /// `{parent, prompt, cwd, label}` → `{runId}` — start one external
    /// run (spawn only; the settle arrives asynchronously).
    pub const METHOD_START: u32 = 0;
    /// `{runId, cause}` → `{}` — stop one external run.
    pub const METHOD_STOP: u32 = 1;
    /// Emit: one external run settled (`{runId, result}`).
    pub const EVENT_SETTLED: &str = "subagents/external-settled";
}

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
    /// [`McpRouteKind`](super::McpRouteKind) label and `session` is the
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

/// The `web/connection/attach` event name.
///
/// `fr-web` emits it once after every row commits, so `fr-web-connection` can
/// `grant` its endpoints to the now-committed `webServer` owner — the
/// activation-time lazy wiring the W0 descriptor pins without a static inject
/// edge.
pub const WEB_ATTACH_EVENT: &str = "web/connection/attach";

/// The `web/exit` event name: the web entry's process-exit request lane.
///
/// The `--help` path prints the web flag family and asks the host to exit 0
/// without binding a port; the host's exit watcher forwards the `{"code": N}`
/// payload to the serve loop (the `headless/exit` precedent).
pub const WEB_EXIT_EVENT: &str = "web/exit";

/// The `web/runtime/ready` event name: the connection row announces the
/// authenticated launch URL once it owns the secret, the scheme, and the
/// advertised surface.
///
/// The carrier (`fr-web`) listens and prints the URL line, runs the exposure
/// warning and `FR_WEB_URL` registration, and hands the URL to the browser.
/// Direction matters: the carrier declares zero static inject, so it can never
/// require `connection` from inside its own activation frame while that row
/// holds its attach frame (`reentrancy_cycle`, measured `44 -> 21 -> 44`).
/// Payload: `{authenticatedUrl, advertisedRoot}`.
pub const WEB_RUNTIME_READY_EVENT: &str = "web/runtime/ready";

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

/// The `web/api/attach` event name.
///
/// `fr-web` emits it once after every row commits (the W1-b
/// `web/connection/attach` precedent), so `fr-web-api` can register its exact
/// routes on the now-committed `webServer` owner — the activation-time lazy
/// wiring the W0 descriptor pins without a static `webServer` edge.
pub const WEB_API_ATTACH_EVENT: &str = "web/api/attach";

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

/// The `'schedule'` service face (owner crate `fr-schedule`,
/// appendix v3 §8.5: list/catalog/history/delete/update).
pub mod schedule {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "schedule";
    /// Face metadata echo (`{plugin, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// One session's active tasks in storage order
    /// (`{sessionId}` → `{records: [ScheduleRecord]}`; the dsh
    /// `@Remote('list')` — record values, not views).
    pub const METHOD_LIST: u32 = 1;
    /// Every active and inactive reminder with its binding
    /// (`{}` → `{entries: [record + {sessionId, status, lastDelivery?}]}`;
    /// the dsh `@Remote('catalog')`, `scheduledAt` then `id` order).
    pub const METHOD_CATALOG: u32 = 2;
    /// One task's saved deliveries, newest-first paged
    /// (`{sessionId, id, limit, before?}` → the dsh
    /// `ScheduleDeliveryHistoryResult` value shape, including the
    /// `{code}` refusal values).
    pub const METHOD_HISTORY: u32 = 3;
    /// Delete one task within its binding
    /// (`{sessionId, id}` → `{id, deleted: true}` or the
    /// `{id, deleted: false, code: 'schedule_not_found'}` value).
    pub const METHOD_DELETE: u32 = 4;
    /// The compare-and-update edit
    /// (`{sessionId, id, expected, change?, title?, prompt?}` → the dsh
    /// `ScheduleUpdateResult` value shape: `{id, updated, record}` or a
    /// `{code}` miss/refusal value).
    pub const METHOD_UPDATE: u32 = 5;
    /// The creation write: the dsh `ScheduleService.create` is the
    /// service-side constructor the `schedule_create` tool body calls
    /// (not an `@Remote` face), so the fr wire band carries it as the
    /// sixth selector.
    ///
    /// `{sessionId, request}` → `{record}` or the `{code, message}`
    /// value refusal.
    pub const METHOD_CREATE: u32 = 6;
}

/// The `'agentPresets'` service face (owner crate `fr-agent-preset`,
/// appendix v3 §8.4).
pub mod agent_presets {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "agentPresets";
    /// Face metadata echo (`{plugin, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// The selection roster (`{}` → `{presets: [...]}`; the dsh
    /// `remoteExportList`).
    pub const METHOD_ROSTER: u32 = 1;
    /// One declaration's rendered document (`{agentPreset}` →
    /// `{agentPreset, content, name?, description?}`; the dsh
    /// `readDocument`).
    pub const METHOD_READ_DOCUMENT: u32 = 2;
    /// The selection write chain (`{agentId, agentPreset}` →
    /// `{agentPreset}`; the dsh `select`).
    pub const METHOD_SELECT: u32 = 3;
    /// The driver mount (`{sessionId}` → `{mounted, preset?}`; the dsh
    /// `composeAgent` setup's `presets.mount`).
    ///
    /// Resolves the session's selected preset from the `agentPreset`
    /// projection and applies its per-session behavior plan idempotently
    /// (the preset executor's restrict/presentAs/search-caps faces).
    /// Absent projections and unknown ids mount nothing — every legacy
    /// session boots unchanged.
    pub const METHOD_MOUNT: u32 = 4;
    /// The declared-composition inventory (`{}` →
    /// `{agentPresets: [{id, name?, isDefault, broken?, rows: [...]}]}`;
    /// the dsh `compositionInventory` the plugin-inventory snapshot
    /// joins).
    ///
    /// One group per declared preset; rows are the flattened declared
    /// plugin list (groups recurse with `disabled` inheritance). fr's
    /// rows are always the boot-composed literal — the `!!js`
    /// conditions are evaluated facts by the time the registry reads
    /// them, so the dsh `'conditional'` enablement has no fr carrier
    /// and every row answers a literal boolean (条 52(e)). No
    /// `fiberPhase` is projected (fr mounts no preset generation; the
    /// inventory adapter stamps the null).
    pub const METHOD_COMPOSITIONS: u32 = 5;
    /// Resolves one identity without starting an Agent (`{agentPreset?}`
    /// → `{agentPreset, broken?}`; the dsh `resolve`).
    ///
    /// An absent `agentPreset` resolves the registry's default
    /// (`selected-default ?? default`, the dsh `defaultId` getter). It is
    /// the single place an entry point learns the default identity, so
    /// the TUI create arm and the web `create` arm cannot resolve
    /// different ids. An unknown id refuses `agent-preset/not-found`
    /// verbatim (the registry's own not-found document).
    pub const METHOD_RESOLVE: u32 = 6;
}

/// The `'messageFeedback'` service face (owner crate `fr-feedback`,
/// appendix v3 §8.5).
pub mod message_feedback {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "messageFeedback";
    /// Face metadata echo (`{plugin, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// `{sessionId}` → `{items: [MessageFeedbackItem]}` — the current
    /// values folded from the session log (the dsh `@Remote list`;
    /// first-creation order).
    pub const METHOD_LIST: u32 = 1;
    /// `{sessionId, messageId, rating, note?, category?, ifVersion}` →
    /// the put result (the dsh `@Remote put`): the ok/failure business
    /// envelope rides the reply body, never the wire failure channel.
    pub const METHOD_PUT: u32 = 2;
    /// `{sessionId, messageId, ifVersion}` → the delete result (the dsh
    /// `@Remote delete`; idempotent absence).
    pub const METHOD_DELETE: u32 = 3;
}

/// The `'sessionFeedback'` service face (owner crate `fr-feedback`,
/// appendix v3 §8.5).
pub mod session_feedback {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "sessionFeedback";
    /// Face metadata echo (`{plugin, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// `{sessionId, text?, category?}` → the record result document.
    ///
    /// The ok envelope carries `value:{recorded:true}`, the failure
    /// `error:{code:'session-not-found', sessionId}` — one log-only
    /// remark on a LIVE session (the dsh `@Remote record`; the
    /// `feedback/record` event the `/feedback` command shares). The
    /// selector sits in the 10+ band: both services of one artifact
    /// share the shell's single dispatch face, so the bands must stay
    /// disjoint (the fr-shell four-band judgment).
    pub const METHOD_RECORD: u32 = 10;
}

/// The `'officeToPdf'` service face (owner crate `fr-office-to-pdf`,
/// appendix v3 §8.5: converter-absent structured unavailability).
pub mod office_to_pdf {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "officeToPdf";
    /// Face metadata echo (`{plugin, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// `{workspaceFileScope, path, priority}` → the render result.
    ///
    /// The converter-absent structured unavailability is the reply
    /// body's failure envelope, never a fabricated PDF (the dsh
    /// `@Remote render` face over an absent engine).
    pub const METHOD_RENDER: u32 = 1;
    /// `{}` → `{generation}` — the rendering generation token (the dsh
    /// `@Remote('generation')` read; constant while the engine is
    /// absent).
    pub const METHOD_GET_GENERATION: u32 = 2;
}

/// The `'pluginInventory'` service face (owner crate `fr-plugin-inventory`,
/// appendix v3 §11.5: read-only assembly snapshot).
pub mod plugin_inventory {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "pluginInventory";
    /// Face metadata echo (`{plugin, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// `{}` → `{entries: [PluginInventoryEntry], managementAvailable}`.
    ///
    /// The read-only assembly snapshot (the dsh `@Remote list`; the
    /// patch-view rows per PRD 19.2 条 29: fiberPhase null, meta
    /// absent). The selector sits at 20: both services of one artifact
    /// share the shell's single dispatch face, so the bands must stay
    /// disjoint (the manager band occupies 1-12; the fr-shell four-band
    /// judgment).
    pub const METHOD_LIST: u32 = 20;
}

/// The `'pluginManager'` service face (owner crate `fr-plugin-inventory`,
/// appendix v3 §11.5: patch/profile rows; install family is a structured
/// refusal per PRD 19.2 §26 — no npm/HMR carrier).
pub mod plugin_manager {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "pluginManager";
    /// Face metadata echo (`{plugin, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// `{}` → `{exemptions: {}, warnings: []}` — the structured refusal
    /// face (the dsh `listVersionExemptions`; fr 自创文案 per 19.2 条 31).
    pub const METHOD_LIST_VERSION_EXEMPTIONS: u32 = 1;
    /// The dsh `setVersionExemption` structured refusal.
    pub const METHOD_SET_VERSION_EXEMPTION: u32 = 2;
    /// `{}` → `{rows: [PluginInfo]}` — the patch-view rows (the dsh
    /// `listPlugins` minus the readOnlyReason arms, PRD 19.2 条 29).
    pub const METHOD_LIST_PLUGINS: u32 = 3;
    /// `{}` → `{rows: []}` — the bundle face (the dsh `listBundles`; the
    /// bundle carrier is invisible, 条 29 `list_bundles` 行=空).
    pub const METHOD_LIST_BUNDLES: u32 = 4;
    /// The dsh `registries` structured refusal (no registry carrier).
    pub const METHOD_REGISTRIES: u32 = 5;
    /// The dsh `inspect` structured refusal.
    pub const METHOD_INSPECT: u32 = 6;
    /// `{id, enabled}` → `ChangeResult` — write the patch row (the dsh
    /// `setPluginEnabled` over the fr.patch.yml disk face, 条 30).
    pub const METHOD_SET_PLUGIN_ENABLED: u32 = 7;
    /// The dsh `setBundleEnabled` face (条 31: not-bundle 臂恒真).
    pub const METHOD_SET_BUNDLE_ENABLED: u32 = 8;
    /// The dsh `installBundle` structured refusal (条 31 fr 自创文案).
    pub const METHOD_INSTALL_BUNDLE: u32 = 9;
    /// The dsh `waitForInstall` face (no install runs → null).
    pub const METHOD_WAIT_FOR_INSTALL: u32 = 10;
    /// The dsh `cancelInstall` face (not-running 恒真).
    pub const METHOD_CANCEL_INSTALL: u32 = 11;
    /// The dsh `removeBundle` structured refusal (条 31 not-removable).
    pub const METHOD_REMOVE_BUNDLE: u32 = 12;
}

/// The `'workspaceChanges'` service face (owner crate `fr-changes`, the
/// dsh `workspace-changes` port; appendix v3 §8.5 deliverables row, the
/// 2026-11-26 ruling-2 real-service twin).
///
/// The dsh `WorkspaceChanges` Host service carries `summary`/`diff`;
/// the fr wire band adds `capture-before`, the synchronized
/// write-intent waterfall's require twin (the 2026-11-26 ruling:
/// the dsh waterfall listener captures BEFORE the tool writes, inside
/// the waterfall, so a fire-and-forget bus emit cannot carry the
/// before snapshot — the tool body synchronously requires the capture
/// and proceeds regardless of the answer; the PRD 19.2 entry records
/// the waterfall → wire-require mapping).
pub mod workspace_changes {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "workspaceChanges";
    /// Face metadata echo (`{plugin, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// `{sessionId, seq}` → `{summary: WorkspaceChangesSummary}` or
    /// `{}` — the summary one `workspace/changes` event announced (the
    /// dsh `summary`; absent once the session was disposed or the
    /// host never recorded it).
    pub const METHOD_SUMMARY: u32 = 1;
    /// `{sessionId, seq, index}` → `{diff: WorkspaceFileDiff}` or
    /// `{}` — one listed file's before/after comparison (the dsh
    /// `diff`; absent for an unknown sequence, index, or disposed
    /// session).
    pub const METHOD_DIFF: u32 = 2;
    /// `{sessionId, targetKey, displayPath}` → `{captured: bool}` —
    /// capture the path's current content as the turn's before snapshot
    /// (the waterfall twin above).
    ///
    /// An unreachable or absent recorder answers `{captured: false}` on
    /// the OK channel: the caller always proceeds with its write (the
    /// dsh deployment-without-the-plugin shape).
    pub const METHOD_CAPTURE_BEFORE: u32 = 3;
}

/// One endpoint kind of the hub's allocated tool-routing triple (the
/// `kind` label on [`mcp_resources::EVENT_TOOLS_ROUTE`]).
///
/// The hub frames one label per dispatch and every connection shell
/// classifies it: an absent or unrecognized label is refused instead of
/// falling through to a tool call, so a damaged frame — or a future fourth
/// endpoint a peer sends first — can never execute a tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpRouteKind {
    /// The tool body call (the frame's `{"call": WireExecution}`).
    Execute,
    /// The result render (`{"args", "value"}` into content blocks).
    Render,
    /// The admission projection (`{"call", "result"}`).
    ProjectContent,
}

impl McpRouteKind {
    /// The label the hub writes into the routing frame.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Execute => "execute",
            Self::Render => "render",
            Self::ProjectContent => "project-content",
        }
    }

    /// Classifies one framed label; `None` for an absent or unknown one.
    #[must_use]
    pub fn from_label(label: Option<&str>) -> Option<Self> {
        match label {
            Some("execute") => Some(Self::Execute),
            Some("render") => Some(Self::Render),
            Some("project-content") => Some(Self::ProjectContent),
            _ => None,
        }
    }
}

/// The `'workflowEngine'` service face (owner crate `fr-workflow-ptc`;
/// dsh `ctx.workflowEngine` plus the fr-own dynamic-channel carrier).
///
/// dsh's engine seam returns a live run handle with in-process promises and
/// callback functions. The fr dynamic channel cannot transport those, so the
/// service exposes non-blocking run handles and the guest-callback endpoints
/// on one face: `start` validates synchronously and returns `{runId}`;
/// `poll` returns the settled result (the tool polls it); `cancel`/`dispose`
/// flip the run's cancellation; the guest callbacks (`100+` band) are the
/// endpoints the PTC workflow guest calls through binding endpoints.
pub mod workflow {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "workflowEngine";
    /// Shell metadata echo.
    pub const METHOD_DESCRIBE: u32 = 0;
    /// Validates and starts one run (`{script, meta, args?, parent, ...}`).
    ///
    /// Invalid meta/script/provider/caps fail synchronously before any event
    /// or run is published; the reply is `{runId, jobId?}`.
    pub const METHOD_START: u32 = 1;
    /// `{runId}` → `{status:"running"}` or `{status:"settled", result}`.
    pub const METHOD_POLL: u32 = 2;
    /// `{runId, reason?}` → `{}` — cancel one run (idempotent; the first
    /// reason wins).
    pub const METHOD_CANCEL: u32 = 3;
    /// `{runId}` → `{}` — cancel if needed and release the settled run
    /// record (idempotent).
    pub const METHOD_DISPOSE: u32 = 4;
    /// Guest binding endpoint: `{runTag, args:{}}` → the worker init JSON.
    pub const METHOD_GUEST_BEGIN: u32 = 100;
    /// Guest binding endpoint: `{runTag, args}` → `{callId, childId}`.
    pub const METHOD_GUEST_START_CHILD: u32 = 101;
    /// Guest binding endpoint: `{runTag, args}` → `{pending:true}` until the
    /// child settles, then the child result JSON.
    pub const METHOD_GUEST_CHILD_RESULT: u32 = 102;
    /// Guest binding endpoint: `{runTag, args:{callId}}` → `null`.
    pub const METHOD_GUEST_DISPOSE_CHILD: u32 = 103;
    /// Guest binding endpoint: `{runTag, args:[progress...]}` → `null`.
    pub const METHOD_GUEST_PROGRESS: u32 = 104;
    /// The kernel event names the engine emits (observe-only).
    pub const EVENT_START: &str = "workflow/start";
    /// A script phase started.
    pub const EVENT_PHASE: &str = "workflow/phase";
    /// A script narration line.
    pub const EVENT_LOG: &str = "workflow/log";
    /// One agent call published a child.
    pub const EVENT_AGENT_START: &str = "workflow/agent-start";
    /// One agent call settled.
    pub const EVENT_AGENT_END: &str = "workflow/agent-end";
    /// A run settled.
    pub const EVENT_END: &str = "workflow/end";
    /// The durable record event names the engine declares and appends.
    pub const RECORD_RUN_START: &str = "tool-workflow/run-start";
    /// Durable member start record.
    pub const RECORD_AGENT_START: &str = "tool-workflow/agent-start";
    /// Durable member end record.
    pub const RECORD_AGENT_END: &str = "tool-workflow/agent-end";
    /// Durable run end record.
    pub const RECORD_RUN_END: &str = "tool-workflow/run-end";
    /// Every record type the engine declares at activation.
    pub const RECORD_TYPES: [&str; 4] = [
        RECORD_RUN_START,
        RECORD_AGENT_START,
        RECORD_AGENT_END,
        RECORD_RUN_END,
    ];
}

/// The `'ptcRuntime'` service face (owner crate `fr-ptc`; dsh
/// `ctx.ptcRuntime` projected onto the fr dynamic channel).
///
/// The methods ride the fr-ptc artifact's `100+` band because one export
/// table serves both `ptc` and `ptcRuntime`. `start` is non-blocking and
/// returns a run id; `poll`/`cancel`/`parse` complete the generic runtime
/// face the workflow engine consumes. Binding functions ride endpoint
/// descriptors (`{service, method, wait?}`); each invocation payload is
/// `{runTag, args}` so a provider can correlate concurrent runs.
pub mod ptc_runtime {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "ptcRuntime";
    /// Shell metadata echo (`{language, isolation, programFormat,
    /// sandboxMode}`).
    pub const METHOD_DESCRIBE: u32 = 100;
    /// `{runTag?, program, bindings, cwd?, timeout_ms?, policy}` →
    /// `{run_id}` — resolve and start one generic PTC run.
    pub const METHOD_START: u32 = 101;
    /// `{run_id}` → `{status:"pending"}` or `{status:"done", outcome}`.
    pub const METHOD_POLL: u32 = 102;
    /// `{run_id, reason?}` → `{}` — cancel one live run.
    pub const METHOD_CANCEL: u32 = 103;
    /// `{body, name}` → `{}` or an error text — parse-only script validation
    /// (the host-side `new vm.Script` check).
    pub const METHOD_PARSE: u32 = 104;
}

/// The `'workflow-tool'` endpoint face (owner crate `fr-tool-workflow`).
pub mod workflow_tool {
    /// The plugin's own endpoint face (the tool row references it).
    pub const SERVICE_NAME: &str = "workflow-tool";
    /// The tool body endpoint.
    pub const METHOD_EXECUTE: u32 = 0;
    /// The output render endpoint.
    pub const METHOD_RENDER: u32 = 1;
    /// The pending-call presentation endpoint.
    pub const METHOD_PRESENT_CALL: u32 = 2;
}

#[cfg(test)]
mod tests {
    use super::McpRouteKind;
    use super::forwarded_events::{self, EventMode, EventProvision, FORWARDED_EVENTS, SessionArg};
    use super::lsp::LspOperation;
    use serde_json::json;

    #[test]
    fn only_the_three_registered_kinds_classify() {
        assert_eq!(
            McpRouteKind::from_label(Some("execute")),
            Some(McpRouteKind::Execute)
        );
        assert_eq!(
            McpRouteKind::from_label(Some("render")),
            Some(McpRouteKind::Render)
        );
        assert_eq!(
            McpRouteKind::from_label(Some("project-content")),
            Some(McpRouteKind::ProjectContent)
        );
        assert_eq!(McpRouteKind::from_label(None), None);
        for unknown in ["", "Execute", "dispatch", "projection"] {
            assert_eq!(McpRouteKind::from_label(Some(unknown)), None, "{unknown}");
        }
    }

    #[test]
    fn labels_round_trip() {
        for kind in [
            McpRouteKind::Execute,
            McpRouteKind::Render,
            McpRouteKind::ProjectContent,
        ] {
            assert_eq!(McpRouteKind::from_label(Some(kind.label())), Some(kind));
        }
    }

    #[test]
    fn only_the_four_lsp_operations_classify() {
        for operation in LspOperation::ALL {
            assert_eq!(
                LspOperation::from_label(operation.label()),
                Some(operation),
                "{}",
                operation.label()
            );
        }
        for unknown in ["", "definition", "HOVER", "gotoDefinition", "references"] {
            assert_eq!(LspOperation::from_label(unknown), None, "{unknown}");
        }
        assert_eq!(
            LspOperation::ALL.map(LspOperation::label),
            [
                "goToDefinition",
                "findReferences",
                "goToImplementation",
                "hover",
            ]
        );
        assert_eq!(
            LspOperation::ALL.map(LspOperation::request_method),
            [
                "textDocument/definition",
                "textDocument/references",
                "textDocument/implementation",
                "textDocument/hover",
            ]
        );
        assert_eq!(
            LspOperation::ALL.map(LspOperation::capability_key),
            [
                "definitionProvider",
                "referencesProvider",
                "implementationProvider",
                "hoverProvider",
            ]
        );
    }

    #[test]
    fn lsp_capability_gate_reads_the_three_present_forms() {
        let capabilities = json!({
            "definitionProvider": true,
            "referencesProvider": {"workDoneProgress": true},
            "implementationProvider": false,
        });
        assert!(LspOperation::GoToDefinition.supports(&capabilities));
        assert!(LspOperation::FindReferences.supports(&capabilities));
        assert!(!LspOperation::GoToImplementation.supports(&capabilities));
        assert!(
            !LspOperation::Hover.supports(&capabilities),
            "an absent capability is not advertised"
        );
    }
    #[test]
    fn the_forwarded_event_whitelist_matches_the_dsh_source() {
        // Byte-for-byte the dsh `API_REMOTE_FORWARDED_EVENTS` (28 entries: 2
        // waterfall + 26 emit; source packages/api/remotes/src/remote-events.ts).
        // A hand audit of the dsh file pins the names, modes and the five
        // session-scoped `api-session/*` notifications; any drift here is a
        // defect the dsh file did not sanction.
        let expected: &[(&str, EventMode, Option<SessionArg>)] = &[
            ("agent-preset/selected", EventMode::Emit, None),
            ("approval/request", EventMode::Waterfall, None),
            (
                "api-session/activity",
                EventMode::Emit,
                Some(SessionArg::First),
            ),
            (
                "api-session/added",
                EventMode::Emit,
                Some(SessionArg::SummaryField),
            ),
            (
                "api-session/error",
                EventMode::Emit,
                Some(SessionArg::First),
            ),
            (
                "api-session/removed",
                EventMode::Emit,
                Some(SessionArg::First),
            ),
            (
                "api-session/status",
                EventMode::Emit,
                Some(SessionArg::First),
            ),
            ("commands/change", EventMode::Emit, None),
            ("deepseek-account/session-expired", EventMode::Emit, None),
            (
                "deepseek-account/model-sign-in-required",
                EventMode::Emit,
                None,
            ),
            ("credentials/record-updated", EventMode::Emit, None),
            ("credentials/reference-updated", EventMode::Emit, None),
            ("goal/activation-changed", EventMode::Emit, None),
            ("cordis/request-run", EventMode::Emit, None),
            ("cordis/request-run-resolved", EventMode::Emit, None),
            ("cordis/dynamic-package", EventMode::Emit, None),
            ("cordis/dynamic-retract", EventMode::Emit, None),
            ("cordis/inspect-query", EventMode::Emit, None),
            ("cordis/inspect-query-resolved", EventMode::Emit, None),
            ("llm/adapters-updated", EventMode::Emit, None),
            ("permission-presets/catalog-changed", EventMode::Emit, None),
            ("plugin-manager/changed", EventMode::Emit, None),
            ("plugin-manager/install-log", EventMode::Emit, None),
            ("plugin-manager/install-state", EventMode::Emit, None),
            ("plugin-market/changed", EventMode::Emit, None),
            ("settings/document-updated", EventMode::Emit, None),
            ("schedule/changed", EventMode::Emit, None),
            ("user-questions/request", EventMode::Waterfall, None),
        ];
        assert_eq!(FORWARDED_EVENTS.len(), expected.len(), "entry count");
        for (row, (event, mode, session_arg)) in FORWARDED_EVENTS.iter().zip(expected) {
            assert_eq!(row.event, *event, "event name");
            assert_eq!(row.mode, *mode, "{event} mode");
            assert_eq!(row.session_arg, *session_arg, "{event} session resource");
        }
        let waterfalls = FORWARDED_EVENTS
            .iter()
            .filter(|row| row.mode == EventMode::Waterfall)
            .count();
        assert_eq!(waterfalls, 2, "two waterfall entries");
    }

    #[test]
    fn each_forwarded_event_provision_is_one_of_the_four_kinds() {
        // The provisioning audit (appendix v3 §11.8) classifies every entry; the
        // seven new emissions this build adds are minted by named producers —
        // the five `api-session/*` notifications by `fr-web-api`, the
        // `settings/document-updated` notification by `fr-settings` (W3-a),
        // and the `llm/adapters-updated` notification by `fr-llm` (W3-b).
        // `agent-preset/selected` flipped to Live (W3-b): `fr-agent-preset`
        // emits it on every committed selection. `schedule/changed` flipped
        // to Live (W4-b): `fr-schedule` emits it after every durable task
        // write (the dsh emitChanged carrier).
        for row in FORWARDED_EVENTS {
            let new_emit = matches!(row.provision, EventProvision::NewEmit);
            let minted = row.event.starts_with("api-session/")
                || row.event == crate::services::settings::EVENT_DOCUMENT_UPDATED
                || row.event == "llm/adapters-updated";
            assert_eq!(new_emit, minted, "{} provisioning", row.event);
        }
        assert_eq!(
            forwarded_events::lookup("agent-preset/selected").map(|row| row.provision),
            Some(EventProvision::Live),
            "the preset selection edge is live (fr-agent-preset emits it)"
        );
        assert_eq!(
            forwarded_events::lookup("schedule/changed").map(|row| row.provision),
            Some(EventProvision::Live),
            "the schedule change edge is live (fr-schedule emits it)"
        );
        let forwarded = FORWARDED_EVENTS
            .iter()
            .filter(|row| row.provision.is_forwarded_emit(row.mode))
            .count();
        // The audited W4-b figure: six live emitters (commands/change, both
        // credentials edges, goal/activation-changed, agent-preset/selected,
        // schedule/changed) + seven new notifications (five `api-session` +
        // settings + llm/adapters-updated).
        assert_eq!(forwarded, 13, "forwarded emit entries (6 live + 7 new)");
    }
}

// Rust guideline compliant 2026-11-07

/// The `'ssh'` service face (owner crate `fr-ssh`).
///
/// The connection owns one OpenSSH master, the versioned helper RPC and the
/// per-stream capability forwarding addresses. Requests are asynchronous
/// handles (`request-start` returns an id; `request-poll` reports
/// pending/done/error) so the dougong per-instance lock is never held across
/// a remote wait, matching the workflow/pm-runtime handle convention.
pub mod ssh {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "ssh";
    /// Shell metadata echo.
    pub const METHOD_DESCRIBE: u32 = 0;
    /// The verified helper handshake coordinates (`{}` → the hello object).
    pub const METHOD_HELLO: u32 = 1;
    /// The verified remote PTC launch configuration (`{}` → the launch
    /// object or an error).
    pub const METHOD_PTC_LAUNCH: u32 = 2;
    /// Starts one helper operation (`{method, params, wait?}` → `{id}`).
    pub const METHOD_REQUEST_START: u32 = 3;
    /// Polls one helper operation (`{id}` → `{status:"pending"}`,
    /// `{status:"done", value}` or `{status:"error", error}`).
    pub const METHOD_REQUEST_POLL: u32 = 4;
    /// Cancels one outstanding helper operation (`{id}` → `{}`).
    pub const METHOD_REQUEST_CANCEL: u32 = 5;
    /// Prepares one authenticated stream forwarding address
    /// (`{path, capability}` → `{path, token}`).
    pub const METHOD_STREAM_ADDRESS: u32 = 6;
    /// Releases one stream forwarding reservation (`{token}` → `{}`).
    pub const METHOD_STREAM_RELEASE: u32 = 7;
}

/// The `'fs-ssh'` provider face (owner crate `fr-fs-ssh`; the fr structural
/// carrier for dsh `fs-ssh`'s remote `ctx.fs` operations).
pub mod fs_ssh {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "fs-ssh";
    /// Shell metadata echo.
    pub const METHOD_DESCRIBE: u32 = 0;
    /// Resolve one path into a remote target.
    pub const METHOD_RESOLVE: u32 = 1;
    /// Observe target metadata.
    pub const METHOD_STAT: u32 = 2;
    /// Path-level metadata preserving a final symlink.
    pub const METHOD_LSTAT: u32 = 3;
    /// Read whole decoded UTF-8 text.
    pub const METHOD_READ_TEXT: u32 = 4;
    /// Open one pull text stream (`{target}` → `{id}`).
    pub const METHOD_STREAM_OPEN: u32 = 5;
    /// Pull one text chunk (`{id}` → `{done, value}`).
    pub const METHOD_STREAM_NEXT: u32 = 6;
    /// Close one text stream (`{id}` → `{}`).
    pub const METHOD_STREAM_CLOSE: u32 = 7;
    /// Read raw bytes with an inclusive cap.
    pub const METHOD_READ_BYTES: u32 = 8;
    /// Read one raw byte window.
    pub const METHOD_READ_BYTE_RANGE: u32 = 9;
    /// List direct children.
    pub const METHOD_LIST_DIR: u32 = 10;
    /// Guarded atomic write.
    pub const METHOD_WRITE_TEXT: u32 = 11;
    /// Guarded atomic literal edit.
    pub const METHOD_EDIT_TEXT: u32 = 12;
    /// Non-recursive directory creation.
    pub const METHOD_MKDIR: u32 = 13;
    /// Filesystem watching refusal.
    pub const METHOD_WATCH: u32 = 14;
}

/// The `'subprocess-ssh'` provider face (owner crate `fr-subprocess-ssh`;
/// the fr structural carrier for dsh `subprocess-ssh`'s remote processes,
/// collected output, control streams and terminals).
pub mod subprocess_ssh {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "subprocess-ssh";
    /// Shell metadata echo.
    pub const METHOD_DESCRIBE: u32 = 0;
    /// Spawn one fully-specified remote subprocess.
    pub const METHOD_SPAWN: u32 = 1;
    /// Read one collected stream without consuming.
    pub const METHOD_READ: u32 = 2;
    /// Bounded wait for settlement.
    pub const METHOD_WAIT: u32 = 3;
    /// Begin remote managed-range termination (idempotent).
    pub const METHOD_TERMINATE: u32 = 4;
    /// Resolve an executable in the remote world.
    pub const METHOD_RESOLVE_EXECUTABLE: u32 = 5;
    /// Write one chunk to streamed stdin.
    pub const METHOD_WRITE: u32 = 6;
    /// Close streamed stdin without terminating the child.
    pub const METHOD_CLOSE_STDIN: u32 = 7;
    /// Bounded slice wait over a collected stream.
    pub const METHOD_WAIT_OUTPUT: u32 = 8;
    /// Retire one settled handle row.
    pub const METHOD_DISPOSE: u32 = 9;
    /// Force-stop every live managed range at host exit.
    pub const METHOD_HOST_EXIT: u32 = 10;
    /// The terminal environment facts.
    pub const METHOD_TERMINAL_ENVIRONMENT: u32 = 100;
    /// Allocate one remote terminal.
    pub const METHOD_TERMINAL_SPAWN: u32 = 101;
    /// Write terminal input.
    pub const METHOD_TERMINAL_WRITE: u32 = 102;
    /// Resize one allocated terminal.
    pub const METHOD_TERMINAL_RESIZE: u32 = 103;
    /// Observe the foreground process group.
    pub const METHOD_TERMINAL_INSPECT: u32 = 104;
    /// Observe conservative shell activity.
    pub const METHOD_TERMINAL_ACTIVITY: u32 = 105;
    /// Deliver a foreground signal.
    pub const METHOD_TERMINAL_SIGNAL: u32 = 106;
    /// Terminate one terminal.
    pub const METHOD_TERMINAL_TERMINATE: u32 = 107;
    /// Await one terminal's direct result.
    pub const METHOD_TERMINAL_DONE: u32 = 108;
    /// Read retained terminal output from a byte offset.
    pub const METHOD_TERMINAL_READ: u32 = 109;
}

/// The `'sandbox-ssh'` provider face (owner crate `fr-sandbox-ssh`; the fr
/// structural carrier for dsh `sandbox-ssh`'s remote confinement queries).
pub mod sandbox_ssh {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "sandbox-ssh";
    /// Shell metadata echo.
    pub const METHOD_DESCRIBE: u32 = 0;
    /// Wrap one argv under the remote host's confinement backend and return
    /// its enforcement facts (`{argv, policy}` → the facts object).
    pub const METHOD_CONFINE: u32 = 1;
}
