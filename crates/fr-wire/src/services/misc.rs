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
    /// Waterfall: one finished model-request attempt (the dsh
    /// `agent/request-finish`; every finish reason dispatches it).
    pub const EVENT_REQUEST_FINISH: &str = "agent/request-finish";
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
    /// Targeted session-event routing: the full event row for the
    /// session-auto-resume observer (`turn/start`, `turn/end`, and
    /// `session/title` only; the unobserved transcript stays off this face).
    pub const EVENT_SESSION_AUTO_RESUME: &str = "session/event-auto-resume";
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
    /// Emit: a previously usable retained PTC environment was permanently
    /// closed (the dsh `ptc-runtime/state-lost`; payload `{runtime, owner}`).
    pub const EVENT_PTC_RUNTIME_STATE_LOST: &str = "ptc-runtime/state-lost";
    /// Emit: the command registry changed (the dsh payload-free
    /// `commands/change` notification; registration and removal).
    pub const EVENT_COMMANDS_CHANGE: &str = "commands/change";
    /// Emit: one command settled for its submitting client (the dsh
    /// client-local `command/executed` acknowledgement; fr carries it
    /// over the kernel bus with the submitting session id).
    pub const EVENT_COMMAND_EXECUTED: &str = "command/executed";
    /// Emit: one durable goal mutation committed (the dsh scoped
    /// `goal/changed`; fr's wire names the session instead of the agent
    /// object and carries `{sessionId, change, initiatedBy}`).
    pub const EVENT_GOAL_CHANGED: &str = "goal/changed";
    /// Emit: one session was disposed (the dsh `session/disposed`
    /// lifecycle edge; the payload carries `{sessionId}`).
    pub const EVENT_SESSION_DISPOSED: &str = "session/disposed";
    /// Emit: the goals provider's activation ended.
    ///
    /// Active goal queries finish with the provider-unavailable error
    /// (fr carrier for the dsh `ctx.inject(['goals'], scope =>
    /// scope.effect(() => () => activity.goalUnavailable()))` disposal
    /// callback).
    pub const EVENT_GOALS_UNAVAILABLE: &str = "goals/unavailable";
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

    /// The dsh `API_REMOTE_FORWARDED_EVENTS` table plus the 0.4
    /// `auxiliary-model/changed` notification (32 entries: 2 waterfall + 30
    /// emit; appendix v3 §11.8).
    ///
    /// Three 0.4 rows are `Dead` or exposed by a live producer:
    /// `llm/models-updated` (fr-llm-deepseek listing change),
    /// `web/providers-changed` (fr-tools-builtin provider registration), and
    /// `plugin-manager/update-state` (no fr producer: no updateBundle / plugin
    /// market capability).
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
            "auxiliary-model/changed",
            EventMode::Emit,
            None,
            EventProvision::Live,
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
            "llm/models-updated",
            EventMode::Emit,
            None,
            EventProvision::Live,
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
            "plugin-manager/update-state",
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
        entry(
            "web/providers-changed",
            EventMode::Emit,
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
    /// Start one managed child (`{provider, label, name?, childId?, request, delivery}`
    /// → `{childId, name, messageId?}`; the dsh `startActivation`).
    pub const METHOD_START: u32 = 1;
    /// Interrupt one live child (`{targetSessionId, authority}` →
    /// `{accepted: true}`; the dsh `interrupt`).
    pub const METHOD_INTERRUPT: u32 = 2;
    /// Send one adjacent-Agent message (`{sender, targetId, content, delivery?}`
    /// → `{messageId}`; the dsh `sendMessage` plus fr-own optional
    /// `delivery: "steer" | "followUp"`, default steer).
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
    /// Resolve the live subagent tree root of one caller (`{agent}` →
    /// `{root}`; the dsh `rootOf`).
    pub const METHOD_ROOT_OF: u32 = 9;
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
    /// The `wait_agent` tool render (`{value}` → `JSON.stringify` text).
    pub const METHOD_WAIT_AGENT_TOOL_RENDER: u32 = 27;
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
    /// The `subagent:identity` context text provider (the caller's
    /// collaboration-tree name and creator guidance, or the unavailable
    /// root fallback).
    pub const METHOD_CONTEXT_IDENTITY_TEXT: u32 = 911;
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
    /// Select a local child's next model (`{childSessionId, provider, model,
    /// reasoningEffort?, authority}` → `{selected}`; the dsh `selectModel`).
    pub const METHOD_SELECT_MODEL: u32 = 28;
    /// Select a local child's model as a trusted user operation
    /// (`{childSessionId, provider, model, reasoningEffort?}` → `{selected}`;
    /// the dsh Remote `selectModelByUser`, catalog-checked).
    pub const METHOD_SELECT_MODEL_BY_USER: u32 = 29;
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

/// The `'schedule'` service face (owner crate `fr-schedule`; the dsh
/// 0.4 Host-wide `ctx.schedule` management API).
pub mod schedule {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "schedule";
    /// Face metadata echo (`{plugin, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// Create one Host task (`{request, actorSessionId?}` → the
    /// `ScheduleCatalogEntry` or a `{code, message}` refusal).
    pub const METHOD_CREATE: u32 = 1;
    /// Read one page of Host tasks (`{request: {active?, limit?, offset?}}`
    /// → the `ScheduleListResult` page or a `{code, message}` refusal).
    pub const METHOD_LIST: u32 = 2;
    /// Read every Host task (`{}` → `{entries: [ScheduleCatalogEntry]}`).
    pub const METHOD_CATALOG: u32 = 3;
    /// Read one task by id (`{id}` → the entry or the
    /// `{id, code: 'schedule_not_found'}` value).
    pub const METHOD_VIEW: u32 = 4;
    /// One task's saved deliveries (`{id, limit, before?}` → the dsh
    /// `ScheduleDeliveryHistoryResult` value shape).
    pub const METHOD_HISTORY: u32 = 5;
    /// Update or delete one task (`{request, actorSessionId?}` → the
    /// `ScheduleEditResult` value shape or a `{code, message}` refusal).
    pub const METHOD_EDIT: u32 = 6;
    /// Remove every ended Host task (`{}` → `{deleted}`).
    pub const METHOD_DELETE_INACTIVE: u32 = 7;
    /// Deliver one task now (`{id}` → the entry, the
    /// `schedule_execution_pending` / `schedule_not_found` value, or a
    /// remote refusal such as `schedule/target-archived`).
    pub const METHOD_RUN: u32 = 8;
    /// Read effective delivery limits (`{}` →
    /// `{newSessionIntervalSeconds}`).
    pub const METHOD_DELIVERY_LIMITS: u32 = 9;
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
    /// The driver mount (`{sessionId, agentPreset?}` → `{mounted,
    /// agentPreset?, failures?}`; the dsh `composeAgent` setup's
    /// `presets.mount`).
    ///
    /// With `agentPreset` resolves and mounts that explicit definition
    /// (unknown/broken refuse with the registry error JSON); without it
    /// resolves the session's selected preset from the `agentPreset`
    /// projection. Absent projections mount nothing — every legacy session
    /// boots unchanged.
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

/// The `'officeKit'` service face (owner crate `fr-office-kit`; dsh
/// `@deepseek-ai/dsh-office-kit` 1:1): shared Office rendering,
/// conversion, recalculation, and authorized workspace-file previews.
///
/// Every method answers the result object on success or a body-level
/// failure envelope `{"error": {"name": "OfficeKitError", "code":
/// "<lowercase code>", "message": "..."}}` (the fs-face body protocol);
/// the lowercase code is the dsh `OfficeKitErrorCode` wire word.
pub mod office_kit {
    /// The provided service name consumers call.
    pub const SERVICE_NAME: &str = "officeKit";
    /// Face metadata echo (`{plugin, service, abiVersion, outputDirectory}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// `{extension, priority, source}` → `{pdf: base64, missingFonts,
    /// cacheKey, generation}` (the dsh `convert`).
    pub const METHOD_CONVERT: u32 = 1;
    /// Render images from one document (the dsh `renderImages`).
    ///
    /// Request `{extension, source, renderer?, pages?, sheet?, range?, dpi?,
    /// maxImages, maxPixels, maxDimension, maxBytes}` → reply `{images:
    /// [{png: base64, width, height, page?, sheet?, range?}], pageCount,
    /// dpi, missingFonts, renderer}`.
    pub const METHOD_RENDER_IMAGES: u32 = 2;
    /// `{extension, format, sheet?, source, output: {owner, name}}` →
    /// `{path, bytes, pageCount?, missingFonts}` (the dsh `convertTo`).
    pub const METHOD_CONVERT_TO: u32 = 3;
    /// `{extension, format, source, output: {owner, name}}` → `{path,
    /// bytes, pageCount?, missingFonts}` (the dsh `recalculate`).
    pub const METHOD_RECALCULATE: u32 = 4;
    /// `{}` → `{runtime: object | null}` (the dsh `discoverRuntime`).
    pub const METHOD_DISCOVER_RUNTIME: u32 = 5;
    /// `{request}` → the interactive editor document (the dsh
    /// `openDocument`; fr has no interactive editor, so the reply is the
    /// `unavailable` failure envelope).
    pub const METHOD_OPEN_DOCUMENT: u32 = 6;
    /// Render one workspace file for preview (the dsh `@Remote render`).
    ///
    /// Request `{workspaceFileScope, path, priority, version?, bytes?}` →
    /// reply `{absolutePath, version, bytes, data: base64, missingFonts,
    /// generation}` or the structured render failure; fr keeps the
    /// structured body the web client reads.
    pub const METHOD_RENDER: u32 = 7;
    /// `{}` → `{generation}` (the dsh `@Remote('generation')` read).
    pub const METHOD_GENERATION: u32 = 8;
    /// `{}` → `{outputDirectory}` — the absolute Host directory of the
    /// private output store (the dsh `officeKit.outputDirectory` read the
    /// tool consumer checks against its execution world).
    pub const METHOD_OUTPUT_DIRECTORY: u32 = 9;
}

/// The `'document-tools'` endpoint face (owner crate `fr-tool-document`;
/// the dsh `tool-document` execute/render/presentCall endpoints).
pub mod document_tools {
    /// The provided service name the tool rows reference.
    pub const SERVICE_NAME: &str = "document-tools";
    /// Face metadata echo (`{plugin, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// `document_render` body endpoint.
    pub const METHOD_RENDER_EXECUTE: u32 = 1;
    /// `document_render` output render endpoint.
    pub const METHOD_RENDER_RENDER: u32 = 2;
    /// `document_render` pending-call presentation endpoint.
    pub const METHOD_RENDER_PRESENT_CALL: u32 = 3;
    /// `document_convert` body endpoint.
    pub const METHOD_CONVERT_EXECUTE: u32 = 4;
    /// `document_convert` output render endpoint.
    pub const METHOD_CONVERT_RENDER: u32 = 5;
    /// `document_convert` pending-call presentation endpoint.
    pub const METHOD_CONVERT_PRESENT_CALL: u32 = 6;
    /// `document_recalculate` body endpoint.
    pub const METHOD_RECALCULATE_EXECUTE: u32 = 7;
    /// `document_recalculate` output render endpoint.
    pub const METHOD_RECALCULATE_RENDER: u32 = 8;
    /// `document_recalculate` pending-call presentation endpoint.
    pub const METHOD_RECALCULATE_PRESENT_CALL: u32 = 9;
}

/// The `'skill-office'` callback face (owner crate `fr-skill-office`):
/// the remote skill-provider endpoints the `skills` registry calls back
/// through `skills#METHOD_REGISTER_PROVIDER`.
pub mod skill_office {
    /// The provided service name.
    pub const SERVICE_NAME: &str = "skill-office";
    /// Face metadata echo (`{plugin, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// `{cwd?}` → `{candidates: [...], complete}` (the dsh provider
    /// `list`).
    pub const METHOD_PROVIDER_LIST: u32 = 1;
    /// `{name, cwd?}` → `{skill: {...} | null}` (the dsh provider `get`).
    pub const METHOD_PROVIDER_GET: u32 = 2;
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

/// The `'workflowLibrary'` service face (owner crate `fr-workflow-library`).
///
/// The saved workflow script library and its dynamic slash-command execution.
pub mod workflow_library {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "workflowLibrary";
    /// Shell metadata echo.
    pub const METHOD_DESCRIBE: u32 = 0;
    /// List the project and user workflow libraries.
    pub const METHOD_LIST: u32 = 1;
    /// Save one workflow script into the library.
    pub const METHOD_SAVE: u32 = 2;
    /// Read one saved workflow script by name.
    pub const METHOD_READ: u32 = 3;
    /// Run one saved workflow script as a background workflow.
    pub const METHOD_RUN: u32 = 4;
    /// Dynamic command endpoint: execute one saved workflow script.
    pub const METHOD_COMMAND: u32 = 5;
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
    /// `{runId}` → `{paused: true}` — pause one live run (fr-own control).
    pub const METHOD_PAUSE: u32 = 5;
    /// `{runId}` → `{paused: false}` — resume one paused run (fr-own control).
    pub const METHOD_RESUME: u32 = 6;
    /// `{runId, seq}` → `{stopped: true}` — interrupt one live agent
    /// attempt (fr-own control).
    pub const METHOD_STOP_AGENT: u32 = 7;
    /// `{runId, seq}` → `{childId, attempt}` — replace one live agent
    /// attempt with a fresh child using the same request (fr-own control).
    pub const METHOD_RESTART_AGENT: u32 = 8;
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
    /// fr-own observation record: full run meta and script (cold replay and
    /// save source).
    pub const OBS_RUN: &str = "workflow-obs/run";
    /// fr-own observation record: one phase entry.
    pub const OBS_PHASE: &str = "workflow-obs/phase";
    /// fr-own observation record: one agent attempt start.
    pub const OBS_AGENT: &str = "workflow-obs/agent";
    /// fr-own observation record: one agent attempt end.
    pub const OBS_AGENT_END: &str = "workflow-obs/agent-end";
    /// fr-own observation record: one operator control action.
    pub const OBS_CONTROL: &str = "workflow-obs/control";
    /// Every fr-own observation record type.
    pub const OBS_RECORD_TYPES: [&str; 5] =
        [OBS_RUN, OBS_PHASE, OBS_AGENT, OBS_AGENT_END, OBS_CONTROL];
    /// Every record type the engine declares at activation (dsh records plus
    /// fr-own observation records).
    pub const ALL_RECORD_TYPES: [&str; 9] = [
        RECORD_RUN_START,
        RECORD_AGENT_START,
        RECORD_AGENT_END,
        RECORD_RUN_END,
        OBS_RUN,
        OBS_PHASE,
        OBS_AGENT,
        OBS_AGENT_END,
        OBS_CONTROL,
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
    /// Guarded atomic hunk patch.
    pub const METHOD_PATCH_TEXT: u32 = 15;
    /// Guarded removal.
    pub const METHOD_DELETE_FILE: u32 = 16;
    /// Guarded move (optionally patched).
    pub const METHOD_MOVE_FILE: u32 = 17;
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
    /// Bounded raw read from a streamed (`pipe`) output disposition.
    pub const METHOD_READ_STREAM: u32 = 11;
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

/// The `'auxiliaryModel'` service face (owner crate `fr-auxiliary-model`,
/// dsh `@deepseek-ai/dsh-auxiliary-model` 1:1): the shared auxiliary model
/// selection plus per-task preference rows and slot resolution.
pub mod auxiliary_model {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "auxiliaryModel";
    /// Shell metadata echo.
    pub const METHOD_DESCRIBE: u32 = 0;
    /// Declare one auxiliary task (`{id, defaultModel, defaultEffort,
    /// label?, notice?}` without a `{task}` select alias).
    pub const METHOD_REGISTER_TASK: u32 = 1;
    /// Register one task's live preference row (`{task, model?,
    /// reasoningEffort?}`).
    pub const METHOD_REGISTER_PREFERENCE: u32 = 2;
    /// Drop one task's preference row (`{task}`).
    pub const METHOD_UNREGISTER_PREFERENCE: u32 = 3;
    /// Resolve one task's route and reasoning effort (`{task, defaultModel,
    /// defaultEffort, primary?}` → `{route, reasoningEffort?}`).
    pub const METHOD_SELECT: u32 = 4;
    /// Read the active task declarations (`{}` → `{tasks: [...]}`).
    pub const METHOD_LIST: u32 = 5;
    /// Drop every declaration and preference owned by one activation
    /// (`{owner}`; the ABI v8 `watch` delivery target).
    pub const METHOD_RELEASE_BY_OWNER: u32 = 6;
    /// Preview Automatic against loaded provider listings without contacting
    /// a provider (`{catalog: {<provider>: ["<model>"] | null}}` →
    /// `{automatic: {provider, model} | "primary" | null}`).
    pub const METHOD_PREVIEW_AUTOMATIC: u32 = 7;
    /// The `AuxiliaryModelError` code for a missing primary route.
    pub const CODE_UNAVAILABLE: &str = "AUXILIARY_MODEL_UNAVAILABLE";
    /// The `AuxiliaryModelError` code for conflicting declarations or
    /// duplicate preference rows.
    pub const CODE_TASK_CONFLICT: &str = "AUXILIARY_TASK_CONFLICT";
    /// The `HarnessError` code for an invalid slot row identity.
    pub const CODE_SLOT_ID_INVALID: &str = "AUXILIARY_SLOT_ID_INVALID";
    /// The `LlmError` code for an unsupported explicit reasoning effort.
    pub const CODE_UNSUPPORTED_EFFORT: &str = "UNSUPPORTED_REASONING_EFFORT";
    /// The bus event one declaration or preference change emits
    /// (`auxiliary-model/changed`).
    pub const EVENT_CHANGED: &str = "auxiliary-model/changed";
}

/// The `'session-environment'` host plugin face (owner crate
/// `fr-session-environment`): the runtime-context text provider endpoint
/// the system-prompt registry calls.
pub mod session_environment {
    /// The provided service name the system-prompt registry calls.
    pub const SERVICE_NAME: &str = "session-environment";
    /// Face metadata echo (`{plugin, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// The `session-environment:other-directories` runtime-context text
    /// endpoint (`{sessionId?}` → bare JSON string; empty when no other
    /// directories are registered).
    pub const METHOD_CONTEXT_TEXT: u32 = 1;
}

/// The `'execHosts'` service face (owner crate `fr-exec-host`): the
/// execution-host metadata registry (dsh `ExecHostRegistry.list/get`).
pub mod exec_host {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "execHosts";
    /// Face metadata echo (`{plugin, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// List registered execution hosts (`{}` → `{hosts: [{handle, displayName}]}`).
    pub const METHOD_LIST: u32 = 1;
    /// Register one execution host metadata entry (`{handle, displayName}`
    /// → `{token}`).
    pub const METHOD_REGISTER: u32 = 2;
    /// Remove one execution host registration (`{token}` → `{removed}`).
    pub const METHOD_UNREGISTER: u32 = 3;
    /// Read one registered execution host (`{handle}` → `{host}` or null).
    pub const METHOD_GET: u32 = 4;
}

/// The `'execHostPolicy'` service face (owner crate `fr-exec-host-policy`):
/// per-Session allowed hosts, host selection, and the `change_host`/
/// `list_host` tool endpoints (dsh `ExecHostPolicyService`).
pub mod exec_host_policy {
    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "execHostPolicy";
    /// Face metadata echo (`{plugin, service, abiVersion}`).
    pub const METHOD_DESCRIBE: u32 = 0;
    /// Read one Session's allowed hosts (`{session}` → `{hosts}`).
    pub const METHOD_ALLOWED_HOSTS: u32 = 1;
    /// Replace one Session's allowed hosts (`{session, hosts}` → `{}`).
    pub const METHOD_SET_ALLOWED_HOSTS: u32 = 2;
    /// Read the current host selection (`{agent}` → `{host}`).
    pub const METHOD_CURRENT_HOST: u32 = 3;
    /// Select the current host (`{agent, host, token?}` → `{}`).
    pub const METHOD_SET_CURRENT_HOST: u32 = 4;
    /// Whether one Session may use more than one machine (`{session}` →
    /// `{canSwitch}`).
    pub const METHOD_CAN_SWITCH_HOSTS: u32 = 5;
    /// The local-host alias (`{}` → `{localAlias}`).
    pub const METHOD_LOCAL_ALIAS: u32 = 6;
    /// The selected-host runtime-context text (`{sessionId?}` → string).
    pub const METHOD_CONTEXT_TEXT: u32 = 7;
    /// The `list_host` tool body (execute frame → `{value}`/`{error}`).
    pub const METHOD_LIST_HOST_EXECUTE: u32 = 100;
    /// The `list_host` result render (`{args, value}` → content blocks).
    pub const METHOD_LIST_HOST_RENDER: u32 = 101;
    /// The `change_host` tool body (execute frame → `{value}`/`{error}`).
    pub const METHOD_CHANGE_HOST_EXECUTE: u32 = 102;
    /// The `change_host` result render (`{args, value}` → content blocks).
    pub const METHOD_CHANGE_HOST_RENDER: u32 = 103;
    /// The `change_host` pending-state card (`{args}` → card).
    pub const METHOD_CHANGE_HOST_PRESENT_CALL: u32 = 104;
}
