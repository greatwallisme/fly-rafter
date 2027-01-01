use super::{
    HostLink, WireGoalSeams, WirePlanSeams, WirePresentSeams, WireRemoteFs, WireSeams,
    WireSessionAppend, WireSessionQuery, WireStandingPolicy, answer_via_endpoints,
    build_web_runtime, declare_change_event, emit_web_providers_changed, read_default_mode,
    register_plan_policy_section, register_projection, register_sections,
    register_sidechat_policy_section, register_tools, watch_release_targets,
};
use crate::service::BuiltinTools;
use crate::shell_env::ShellEnvRegistry;
use serde_json::Value;
use serde_json::json;
use std::sync::Arc;

/// The four pushed projection cells (the 3A push ruling): the
/// registrant self-holds each fold's state, folds every mirrored
/// `session/event` incrementally, and pushes the full four-key map
/// through the registry's `update` face whenever any cell changes. The
/// read side answers the pushed cell with no fold relay, so the
/// prompt-assembly ring (state-of relay vs. the held instance locks)
/// stays structurally cut. Each session keeps its own cell set (dsh
/// `cells.get(session)`), so alternating sessions never re-seed.
#[derive(Debug, Default, Clone)]
pub(super) struct ProjectionCells {
    /// The todo snapshot (null until one `todo/write` lands).
    pub(super) todos: Value,
    /// The goal replay state.
    pub(super) goal: crate::goal::GoalProjectionState,
    /// The timed-question fold.
    pub(super) questions: crate::user_questions::FoldState,
    /// The plan-mode fold.
    pub(super) plan: crate::plan_mode::PlanUnitState,
    /// The side-conversation list fold.
    pub(super) side_conversations: crate::side_conversations::State,
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ProjectionChanges(pub(super) u8);

impl ProjectionChanges {
    pub(super) const TODOS: u8 = 1 << 0;
    pub(super) const GOAL: u8 = 1 << 1;
    pub(super) const QUESTIONS: u8 = 1 << 2;
    pub(super) const PLAN: u8 = 1 << 3;
    pub(super) const SIDE_CONVERSATIONS: u8 = 1 << 4;

    pub(super) const fn any(self) -> bool {
        self.0 != 0
    }

    pub(super) fn includes(self, key: &str) -> bool {
        key == crate::todo::PROJECTION_KEY && self.0 & Self::TODOS != 0
            || key == crate::goal::PROJECTION_KEY && self.0 & Self::GOAL != 0
            || key == crate::user_questions::PROJECTION_KEY && self.0 & Self::QUESTIONS != 0
            || key == crate::plan_mode::PROJECTION_KEY && self.0 & Self::PLAN != 0
            || key == crate::side_conversations::PROJECTION_KEY
                && self.0 & Self::SIDE_CONVERSATIONS != 0
    }
}

impl ProjectionChanges {
    pub(super) const fn mark(&mut self, flag: u8) {
        self.0 |= flag;
    }
}

impl ProjectionCells {
    /// Folds one mirrored session event into every cell (each fold's
    /// per-event apply; every fold is latest-wins, so one event is one
    /// state step); answers which cells changed.
    pub(super) fn apply(&mut self, event: &Value) -> ProjectionChanges {
        let mut changed = ProjectionChanges::default();
        let todos = crate::todo::apply_event_state(&self.todos, event);
        if todos != self.todos {
            self.todos = todos;
            changed.mark(ProjectionChanges::TODOS);
        }
        let goal = crate::goal::apply_goal_projection(&self.goal, event);
        if goal != self.goal {
            self.goal = goal;
            changed.mark(ProjectionChanges::GOAL);
        }
        let questions = crate::user_questions::apply_event(&self.questions, event);
        if questions != self.questions {
            self.questions = questions;
            changed.mark(ProjectionChanges::QUESTIONS);
        }
        let plan = crate::plan_mode::apply_event(&self.plan, event);
        if plan != self.plan {
            self.plan = plan;
            changed.mark(ProjectionChanges::PLAN);
        }
        if self.side_conversations.apply(event) {
            changed.mark(ProjectionChanges::SIDE_CONVERSATIONS);
        }
        changed
    }

    /// The full four-key state map for one `update` push (each cell's
    /// value is the unit's INTERNAL fold state — the dsh
    /// `ProjectionCheckpoint` contract, `val: structuredClone(cell.state)`:
    /// the host-side readers (the plan controller's narration/policy reads,
    /// the goal service's projection replay state) consume the same
    /// state-of/checkpoint faces and need the host keys).
    pub(super) fn states(&self) -> std::collections::BTreeMap<&'static str, Value> {
        let mut states = std::collections::BTreeMap::new();
        states.insert(crate::todo::PROJECTION_KEY, self.todos.clone());
        states.insert(crate::goal::PROJECTION_KEY, self.goal.to_value());
        states.insert(
            crate::user_questions::PROJECTION_KEY,
            serde_json::to_value(&self.questions).unwrap_or_else(|_| json!({})),
        );
        states.insert(
            crate::plan_mode::PROJECTION_KEY,
            serde_json::to_value(&self.plan).unwrap_or_else(|_| json!({})),
        );
        states.insert(
            crate::side_conversations::PROJECTION_KEY,
            serde_json::to_value(&self.side_conversations).unwrap_or_else(|_| json!({})),
        );
        states
    }

    /// The CLIENT views (the dsh `wire.view` crops) for the same four keys.
    ///
    /// They ride every push next to the internal states: the relay must
    /// never call back into this activation to compute a view — that would
    /// be an owner → relay → owner instance-lock cycle (`reentrancy_cycle`).
    /// dsh computes `wire.view` in the registrant for the same reason; here
    /// the value rides the push instead of a callback, which is the only
    /// structural difference.
    pub(super) fn views(&self) -> std::collections::BTreeMap<&'static str, Value> {
        let mut views = std::collections::BTreeMap::new();
        // `todos`: `view: state => state`.
        views.insert(crate::todo::PROJECTION_KEY, self.todos.clone());
        // `goal`: `view: state => state.current`.
        views.insert(
            crate::goal::PROJECTION_KEY,
            self.goal
                .to_value()
                .get("current")
                .cloned()
                .unwrap_or(Value::Null),
        );
        // `userQuestions`: `view: state => state.questions`.
        views.insert(
            crate::user_questions::PROJECTION_KEY,
            serde_json::to_value(&self.questions.questions).unwrap_or_else(|_| json!({})),
        );
        // `plan`: the `{active, pending}` crop.
        views.insert(
            crate::plan_mode::PROJECTION_KEY,
            crate::plan_mode::wire_view(&self.plan),
        );
        // `sideConversations`: `view: state => [...state.ids]`.
        views.insert(
            crate::side_conversations::PROJECTION_KEY,
            self.side_conversations.view(),
        );
        views
    }
}

/// The activation's projection bookkeeping: per-session cell sets keyed by
/// session id (dsh `cells.get(session)`, session-projection index.ts
/// 365-380) so alternating sessions stop re-seeding the whole log on every
/// message (session.md item 11). A cell set lives exactly as long as its
/// session is known to the activation: it is dropped on the disposal edge
/// (`session/disposed`, wired through [`EV_SESSION_DISPOSED`] below), never
/// evicted while live. Evicting a live session would strand it on a stale
/// checkpoint whose re-seed can never rejoin the registry watermark —
/// silently wrong projection values — so the map is bounded by the session
/// count, matching dsh's per-session lifetime ownership.
#[derive(Default)]
pub(super) struct ProjectionState {
    pub(super) sessions: std::collections::HashMap<String, ProjectionCells>,
}

impl ProjectionState {
    /// The cells for one session (mutable — the fold advances them);
    /// `None` when the session has no live cell set (the caller seeds).
    pub(super) fn cells_for(&mut self, session: &str) -> Option<&mut ProjectionCells> {
        self.sessions.get_mut(session)
    }

    /// Inserts one freshly seeded set for a session.
    pub(super) fn insert_cells(&mut self, session: String, cells: ProjectionCells) {
        self.sessions.insert(session, cells);
    }

    /// Drops one disposed session's cell set (the disposal edge). The next
    /// event under that id re-seeds from the checkpoint, which is the
    /// correct fold for a fresh incarnation (a disposed id that returns is
    /// a re-created session, not a continuation).
    pub(super) fn forget_session(&mut self, session: &str) {
        let () = self.sessions.remove(session).map_or((), |_cells| ());
    }

    /// The live cell-set count (the reclamation pin).
    #[cfg(test)]
    pub(super) fn session_count(&self) -> usize {
        self.sessions.len()
    }
}

/// The tools fabric state: the composed runtime over one copied
/// vtable.
pub struct BuiltinState {
    pub(super) tools: BuiltinTools,
    pub(super) fs: Arc<crate::fs_domain::FsDomain>,
    pub(super) gate: crate::observation::ObservedStateGate,
    /// The activation's outbound seam copy the `'skills'` serve face
    /// requires its session reads through (the session-query engine
    /// holds its own copy; `Copy`).
    pub(super) link: HostLink,
    /// The spill listeners' CPS pairing stash (the enter leg parks the
    /// call and result; the exit leg consumes them).
    pub(super) pending: std::sync::Mutex<std::collections::HashMap<(u32, u64), (Value, Value)>>,
    /// The per-session search-cap overlay (a preset may vary the over-cap
    /// glob page per session).
    pub(super) search_caps: crate::search_core::SearchCapOverlays,
    /// The four pushed projection cells (the 3A push ruling; the
    /// session-mirror listener folds and pushes through this map).
    pub(super) projections: std::sync::Mutex<ProjectionState>,
    /// The completion-notice machine's queue sender; dropping it ends
    /// the worker at teardown.
    pub(super) tasks: Option<std::sync::mpsc::Sender<crate::job_notice::NoticeTask>>,
    /// The notice worker's join handle (joined before the state drops).
    pub(super) worker: Option<std::thread::JoinHandle<()>>,
    /// The user-question answerer endpoint chain (the M2 registration
    /// face; the ask face captured a clone at assembly).
    pub(super) answerers: Arc<crate::user_questions::Answerers>,
    /// The queued `userQuestions.answer` replies (the dsh `queuedReplies`
    /// map: steer accepted but the message not yet observed in the log;
    /// the answer face inserts on accept, retires on the durable reply or
    /// the session's disposal, and teardown drops the whole set — a row
    /// that outlives its session must not refuse future answers forever).
    pub(super) queued_replies: std::sync::Mutex<std::collections::BTreeSet<(String, String)>>,
    /// The plan-mode controller (the `/plan` command's `get`/`set` face
    /// and the pre-step pending flush).
    pub(super) plans: Arc<crate::plan_controller::PlanController>,
}

impl std::fmt::Debug for BuiltinState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BuiltinState").finish_non_exhaustive()
    }
}

impl BuiltinState {
    /// Assembles the state over one copied vtable with the default web
    /// configuration; `None` declines the activation fail-closed.
    #[must_use]
    pub fn try_new(link: Option<HostLink>) -> Option<Self> {
        Self::try_new_with_config(link, &crate::web_config::WebConfig::default())
    }

    /// Assembles the state over one copied vtable with the resolved web
    /// configuration and the default terminal/persistent settings.
    #[must_use]
    pub fn try_new_with_config(
        link: Option<HostLink>,
        web_config: &crate::web_config::WebConfig,
    ) -> Option<Self> {
        Self::try_new_with_configs(
            link,
            web_config,
            &crate::terminal_tools::TerminalConfig::default(),
            &crate::persistent::PersistentConfig::default(),
        )
    }

    /// Assembles the state over one copied vtable with the resolved web,
    /// terminal, and persistent configurations; `None` declines the
    /// activation fail-closed.
    #[must_use]
    pub fn try_new_with_configs(
        link: Option<HostLink>,
        web_config: &crate::web_config::WebConfig,
        terminal_config: &crate::terminal_tools::TerminalConfig,
        persistent_config: &crate::persistent::PersistentConfig,
    ) -> Option<Self> {
        Self::try_new_with_configs_and_backend(
            link,
            web_config,
            terminal_config,
            persistent_config,
            "local",
            false,
            &crate::ask_config::AskConfig::default(),
            &crate::todo_reminder::ReminderConfig::default(),
            crate::job_tools::BAKED_INLINE_OUTPUT_BYTES,
        )
    }

    /// Assembles the state with the selected filesystem backend (`local`
    /// or `ssh`); the SSH selection delegates the fs domain to the granted
    /// `'fs-ssh'` provider face while every tool body keeps the same
    /// `FsDomain` facade.
    #[expect(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "the assembly mirrors the dsh plugin composition one arm per domain; a params struct would hide the correspondence"
    )]
    #[must_use]
    pub fn try_new_with_configs_and_backend(
        link: Option<HostLink>,
        web_config: &crate::web_config::WebConfig,
        terminal_config: &crate::terminal_tools::TerminalConfig,
        persistent_config: &crate::persistent::PersistentConfig,
        fs_backend: &str,
        observation_enabled: bool,
        ask_config: &crate::ask_config::AskConfig,
        reminder_config: &crate::todo_reminder::ReminderConfig,
        inline_output_bytes: usize,
    ) -> Option<Self> {
        let link = link?;

        // Advertise the execution-world filesystem backend to the `llm`
        // face before this plugin's `fs` service commits. Path-only
        // readers (the meter's file handle text and provider request
        // projection) resolve the pure local mapping in-process and keep
        // the remote world's no-path arm, so they never require this
        // plugin's `fs` face while a tool call holds its instance lock
        // across an approval wait.
        let backend_payload = serde_json::to_vec(&json!({ "backend": fs_backend })).ok()?;
        if let Err(error) = link.require(
            fr_wire::services::llm::SERVICE_NAME,
            fr_wire::services::llm::METHOD_SET_FS_BACKEND,
            &backend_payload,
        ) {
            eprintln!("fr-tools-builtin: fr-llm fs-backend advertisement refused: {error}");
            return None;
        }

        // The D31 grants: the tools fabric consumes the execute/render
        // endpoints; the projection relay consumes the fold endpoint.
        link.grant(
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::builtin::SERVICE_NAME,
        )
        .ok()?;
        link.grant(
            fr_wire::services::session_projections::SERVICE_NAME,
            fr_wire::services::builtin::SERVICE_NAME,
        )
        .ok()?;
        // The 2026-11-09 22h cycle-cut ruling: fr-agent-loop declares
        // `skills` (this crate's face), so this crate's former `agent`
        // inject is replaced by fr-agent-loop's D31 grant — the cycle
        // agent-loop → skills → tools-builtin → agent closes at the
        // grant. The loop-side descriptor inject is the capability the
        // child realm driver consumes directly; the reverse consumer
        // (this crate's completion notices) rides the grant.
        // The 2026-11-05 18d cycle-cut ruling (the declared-inject
        // twin of the two rulings above): fr-working-directory consumes
        // this crate's `fs` service, and this crate declares
        // `working-directory` — a declared fs inject would close the
        // declaration cycle and gate both activations. The capability
        // rides a grant; the timing holds: this crate's declared
        // working-directory inject gates this setup on the target's
        // commit, so the grant's target is committed here.
        link.grant(
            fr_wire::services::working_directory::SERVICE_NAME,
            fr_wire::services::fs::SERVICE_NAME,
        )
        .ok()?;
        // The 2026-11-05 first-real-turn ruling (user-approved; the
        // mechanism per this file's own D31 judgments): the prompt
        // assembly requires the registered sections' textProvider
        // endpoints (the plan-policy section's 905) on the assembling
        // crate's own vtable, so the capability rides a grant instead of
        // a system-prompt inject — a declared inject would close the
        // declaration cycle system-prompt -> builtin-tools -> approval ->
        // system-prompt (the boot fatal the first real turn caught; the
        // fr-approval section's grant is the identical judgment). The
        // timing holds: this crate injects system-prompt, so the target
        // commits before this setup runs, and the endpoint requires fire
        // only at assemble time.
        link.grant(
            fr_wire::services::system_prompt::SERVICE_NAME,
            fr_wire::services::builtin::SERVICE_NAME,
        )
        .ok()?;
        let escalation = read_default_mode(&link)?;
        // The composition gate (the dsh `ctx.inject(['attachments'], …)`
        // conditional registration): without a committed durable store
        // the deployment cannot durably commit image bytes, so the tool
        // never registers; the execute body keeps a defensive re-check
        // for direct callers.
        let attachments_mounted = link
            .require(
                fr_wire::services::attachments::SERVICE_NAME,
                fr_wire::services::attachments::METHOD_DESCRIBE,
                b"{}",
            )
            .is_ok();
        // The completion-notice machine: the queue and the plugin-owned
        // worker thread (joined at teardown; the pump discipline). The
        // worker rides a copy of the shared HostLink — its requires
        // serialize through the host contract like every other consumer
        // thread.
        let (tasks, receiver) = std::sync::mpsc::channel::<crate::job_notice::NoticeTask>();
        let notices = Arc::new(crate::job_notice::NoticeState::new(
            tasks.clone(),
            crate::job_tools::BAKED_DELIVERY,
            crate::job_tools::BAKED_WAKE_BUDGET,
            inline_output_bytes,
        ));
        let todo_reminders = Arc::new(crate::todo_reminder::ReminderRuntime::new(*reminder_config));

        // The managed-environment registry over the resolved home and the
        // launcher's profile facts (FR_PROFILE / FR_PROFILE_DIR).
        let env = ShellEnvRegistry::new(None).ok()?.with_launch_profile();

        // The in-crate fs domain (the dsh ctx.fs isomorph; the `'fs'`
        // service and the skills provider own it — the working-directory
        // domain moved to its owner plugin in 18d and consumes this
        // service over the wire).
        let config = crate::fs_domain::FsDomainConfig::new().ok()?;
        let policy = WireStandingPolicy { link };
        let domain = crate::fs_domain::FsDomain::new(
            config,
            Box::new(policy),
            escalation.first().map(|mode| (*mode).to_owned()),
        );
        let fs = Arc::new(if fs_backend == "ssh" {
            domain.with_remote(Arc::new(WireRemoteFs { link }))
        } else {
            domain
        });

        // The todo domain over the wire append seam (the baked
        // `allow-parallel-in-progress: true` bundle judgment).
        let lists = crate::todo::TodoLists::new(true, Box::new(WireSessionAppend { link }));

        // The goal domain over the wire read/append/relay seams (the
        // baked `default-max-goal-rounds: 256` and
        // `blocked-after-consecutive-rounds: 3` defaults; the bundle
        // adds no goal config rows — the dsh base judgment).
        let goals = crate::goal_service::Goals::new(Box::new(WireGoalSeams { link }));

        let env_arc = Arc::new(env);
        let seams = WireSeams {
            link,
            env: Arc::clone(&env_arc),
        };
        let answerers = Arc::new(crate::user_questions::Answerers::new());
        let ask_answerers = Arc::clone(&answerers);
        let ask = crate::interaction_tools::InteractionState::production_ask_with(
            move |agent, questions| answer_via_endpoints(link, &ask_answerers, agent, questions),
            move |agent| !crate::plugin_shell::goal_and_plan::session_is_subagent(link, agent),
        );
        let plans = Arc::new(crate::plan_controller::PlanController::new(Box::new(
            WirePlanSeams { link },
        )));
        let interactions = Arc::new(crate::interaction_tools::InteractionState {
            questions: crate::user_questions::TimedWaits::default(),
            plans: Box::new(WireGoalSeams { link }),
            ask,
            disposed: false,
            user_questions_present: true,
            plan_controller: Some(Arc::clone(&plans)),
        });
        let session_query = Arc::new(crate::session_query_tools::SessionQueryRuntime {
            engine: Arc::new(crate::session_query::SessionQueryEngine::new(
                Arc::new(WireSessionQuery { link }),
                crate::session_query::EngineConfig::default(),
            )),
            search: Arc::new(WireSessionQuery { link }),
            max_search_results: crate::session_query_tools::BAKED_MAX_SEARCH_RESULTS,
        });
        // The web runtime over the row config's provider sections and
        // provider pins (the dsh base composition's rows map onto this
        // row's `web` and `web-*` groups).
        let web = build_web_runtime(web_config)?;
        // The skill runtime over the single-layer registry (Q93-A): the
        // baked collect-cache cap (the dsh `DEFAULT_COLLECT_CACHE_ENTRIES`
        // judgment), the filesystem provider registers first (the dsh
        // base composition's only skill provider), and the toolVisible
        // gate flips right after the registration row landed in
        // `register_tools` above.
        let registry = std::sync::Arc::new(
            crate::skill_runtime::SkillRegistry::new(
                crate::skill_runtime::DEFAULT_COLLECT_CACHE_ENTRIES,
            )
            .ok()?,
        );
        // The filesystem provider over the in-crate fs domain and the
        // process environment (the dsh `$DSH_HOME` resolution chain; the
        // baked config carries no overrides, so the defaults resolve the
        // real roots).
        let skills_provider = crate::skill_filesystem::FileSystemSkillProvider::new(
            std::sync::Arc::downgrade(&registry),
            std::sync::Arc::clone(&fs),
            &crate::skill_filesystem::FileSystemProviderConfig::default(),
            &|key: &str| fr_config::process::var(key).ok(),
        )
        .ok()?;
        // The registration disposer never fires: the teardown drops the
        // whole registry and the provider's Drop stops its watch thread
        // (the kernel reverses the activation; the dsh provider
        // registration is likewise never unregistered).
        drop(
            registry
                .register_provider(|_| Ok(Box::new(skills_provider)))
                .ok()?,
        );
        let skills = std::sync::Arc::new(crate::skill_tools::SkillRuntime {
            catalog_description_max_length:
                crate::skill_tools::resolve_catalog_description_max_length(
                    crate::skill_tools::DEFAULT_CATALOG_DESCRIPTION_MAX_LENGTH,
                )
                .ok()?,
            registered: std::sync::atomic::AtomicBool::new(false),
            next_id: std::sync::Arc::new(|| {
                fr_wire::ids::MessageId::new(uuid::Uuid::new_v4().to_string())
            }),
            registry,
        });
        // The registration row landed in `register_tools` above (the
        // dsh `ctx.tools.get('skill', agent) === skillTool` gate); the
        // gate flip is the row's liveness fact.
        if crate::skill_tools::BAKED_SKILL_TOOLS {
            skills.mark_registered();
        }
        let tools = BuiltinTools::new(
            Box::new(seams),
            env_arc,
            Arc::new(lists),
            Arc::new(goals),
            Arc::clone(&notices),
            Arc::clone(&todo_reminders),
            Some(link),
            Arc::clone(&interactions),
            Arc::clone(&session_query),
            std::sync::Arc::new(crate::terminal_tools::FinalizeParks::default()),
            std::sync::Arc::new(crate::persistent::PersistentShells::default()),
            std::sync::Arc::new(crate::inspect_tools::InspectRegistry::new()),
            None,
            std::sync::Arc::new(web),
            web_config.clone(),
            *ask_config,
            Some(std::sync::Arc::clone(&skills)),
            crate::present_tool::PresentTool::new(
                crate::present_tool::DEFAULT_MAX_FILES,
                std::sync::Arc::clone(&fs),
                Box::new(WirePresentSeams { link }),
            ),
            *terminal_config,
            persistent_config.clone(),
        )
        .ok()?;

        // Kernel-reversed cross-plugin registrations: the watch records
        // precede the registrations, so a failure from here on (including
        // the checks below) delivers the releases in the failed-setup
        // effect rollback.
        watch_release_targets(&link)?;
        register_sections(&link, web_config)?;
        register_plan_policy_section(&link)?;
        register_sidechat_policy_section(&link)?;
        register_projection(&link)?;
        register_tools(
            &link,
            !escalation.is_empty(),
            attachments_mounted,
            web_config,
            terminal_config,
            ask_config,
        )?;
        // Agents created before this service loaded receive no creation
        // event (dsh `agents.list()` at load): offer the exit tool to every
        // live Agent whose plan mode was already entered.
        plans.offer_exit_all();

        // The last fallible cross-plugin step: the idempotent vocabulary
        // declaration. A failure here still delivers the watch releases,
        // and the declaration is retry-safe. (The schedule domain open
        // and its runtime thread moved to `fr-schedule` — the W4-b
        // migration ruling; the four tools forward over the wire.)
        declare_change_event(&link)?;

        // Plugin-owned workers spawn only after every fallible step: a
        // failed activation cannot leak a thread.
        let worker = crate::job_notice::spawn_notice_worker(Arc::clone(&notices), receiver, link);
        // The dsh `web` service emits `web/providers-changed` after each
        // provider registration; fr registers its configured providers once
        // during activation, so the announcement fires once after the
        // activation succeeds (payload-free, `{args:[]}` wire shape).
        emit_web_providers_changed(&link);

        Some(Self {
            tools,
            fs,
            gate: crate::observation::ObservedStateGate::new(observation_enabled),
            link,
            pending: std::sync::Mutex::new(std::collections::HashMap::new()),
            search_caps: crate::search_core::SearchCapOverlays::default(),
            projections: std::sync::Mutex::new(ProjectionState::default()),
            tasks: Some(tasks),
            worker: Some(worker),
            answerers,
            queued_replies: std::sync::Mutex::new(std::collections::BTreeSet::new()),
            plans,
        })
    }

    /// The hosted runtime (tests drive the wire face).
    #[must_use]
    pub const fn tools(&self) -> &BuiltinTools {
        &self.tools
    }

    /// The hosted fs domain (tests drive the wire face).
    #[must_use]
    pub const fn fs(&self) -> &Arc<crate::fs_domain::FsDomain> {
        &self.fs
    }

    /// The hosted observation gate (the fs tool bodies' policy slot).
    #[must_use]
    pub const fn gate(&self) -> &crate::observation::ObservedStateGate {
        &self.gate
    }
}

/// The consumer-side wire mirror of the `session/event` payload (the
/// shared mirror shape every listener decodes; the compaction artifact
/// keeps its own copy). The `sessionId` keys each session's own cell set
/// (dsh per-session cells; the Phase-11 fix replaced the old
/// single-active-session map).
#[derive(serde::Deserialize)]
pub(super) struct SessionEventMirror {
    /// The mirrored log event (the `{type, seq, time, data}` shape).
    pub(super) event: Value,
}

/// The minimal session-event envelope: the listener needs the session id and
/// event type before deciding whether the four projected folds consume the
/// event at all. Skipping the full `Value` tree for unrelated events avoids
/// allocating hundreds of KiB for every assistant/tool event.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SessionEventHeaderMirror {
    pub(super) session_id: String,
    pub(super) event: EventTypeMirror,
}

/// The event type only (the rest of `event` is skipped by serde without
/// allocation).
#[derive(serde::Deserialize)]
pub(super) struct EventTypeMirror {
    #[serde(rename = "type", default)]
    pub(super) kind: Option<String>,
}
