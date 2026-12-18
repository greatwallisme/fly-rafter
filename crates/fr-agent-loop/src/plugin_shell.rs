// Rust guideline compliant 2026-10-27
//! The C-ABI dylib plugin shell (PRD 4.5): fr-agent-loop's artifact
//! surface over the dougong dynamic channel.
//!
//! Kernel-family edge: this module and [`crate::outbound`] are the only
//! `dougong-abi` consumers; the rest of the crate stays a plain rlib.
//!
//! This is the first fr plugin that retains the ABI v3 outbound vtable:
//! `setup` copies `HostExports` by value into the shell state (callable
//! until `teardown` returns) and loop threads receive [`Outbound`] copies
//! built from it. Inbound agent-service entries are
//! quick-enqueue-then-wake (PRD decision 46, Q79-A): a host `call` never
//! runs control flow; the session's loop thread drains its mailbox and
//! owns every durable mutation (inbox splice persistence, abort latch).
//!
//! The event listeners obey the on-event fast-path invariant: no
//! `require`, no blocking — parse the notification, raise the session's
//! one-bit pending wake, return. `llm/chunk-ready` carries
//! `{session_id, generation_id}`; `tools/settled` carries only the
//! settling call's token (no session routing), so its wake fans out to
//! every session mailbox. Ordering, duplication, and loss are all
//! harmless because the loop thread pulls the real facts from its
//! authoritative sources — the provider's per-generation buffer and the
//! tools settlement queue — and the wake is a single pending bit, not a
//! fact cache (Q84-B2).
//!
//! Thread discipline: every plugin-owned thread is joined before
//! `teardown` returns (vtable calls after `teardown` are documented
//! undefined behavior). The driver-body batch fills the driver registry;
//! this shell performs the shutdown-broadcast-and-join half.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex};

use dougong_abi::{ABI_VERSION, HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_wire::message::Message;
use serde::Deserialize;

use crate::agent_events::AgentEvents;
use crate::configured_agents::{ConfiguredCall, FailureReport};
use crate::driver::{AgentOptions, LoopDriver};
use crate::driver_factory::{production_deps, spawn_driver, validated_max_tokens};
use crate::inbox::InboxTarget;
use crate::outbound::Outbound;
use crate::realm_parent::{
    REALM_ADOPT_PAYLOAD, Role, SpawnedRealm, own_artifact_path, validate_realm_adopt_payload,
};
use crate::session_reads::SessionReadsClient;

/// The provided service name consumers call, and the seven method
/// selectors of the `'agent'` face — the constants live in the
/// shell-free [`crate::agent_service`] module (dependent artifacts share
/// them without pulling this shell's FFI export object into their
/// link); the re-exports keep this path stable.
pub use crate::agent_service::{
    METHOD_CANCEL, METHOD_CREATE, METHOD_DESCRIBE, METHOD_DISPOSE, METHOD_FOLD, METHOD_FOLD_INBOX,
    METHOD_FOLLOWUP, METHOD_INBOX_MUTATE, METHOD_INJECT, METHOD_LIVE, METHOD_LIVE_SET,
    METHOD_MAINTENANCE_BEGIN, METHOD_MAINTENANCE_END, METHOD_MAINTENANCE_POLL, METHOD_REALM_ADOPT,
    METHOD_RESUME, METHOD_SEND, METHOD_SET_OPTIONS, METHOD_STATUS, METHOD_STEER, METHOD_VIEW_INBOX,
    SERVICE_NAME,
};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-agent-loop";

/// Event id the descriptor's listen map binds to `llm/chunk-ready`.
pub const EV_CHUNK_READY: u32 = 1;

/// The provider stream notification event name (Q84-B2).
pub const EVENT_CHUNK_READY: &str = "llm/chunk-ready";

/// Event id the descriptor's listen map binds to `tools/settled`.
pub const EV_TOOLS_SETTLED: u32 = 2;

/// The tool settle notification event name (the Q84-B2 pattern applied to
/// the tools fabric; the tools service emits it from its dispatch worker).
pub const EVENT_TOOLS_SETTLED: &str = "tools/settled";

/// The descriptor the loader consumes: provides the `agent` service,
/// injects the seven consumed services, listens for the provider stream
/// and tool settle notifications. The version is sourced from crate
/// metadata so it cannot drift from the artifact.
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-agent-loop\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"agent\"],\"inject\":[\"llm\",\"tools\",\"system-prompt\",",
    "\"session-persistence\",\"session-projections\",\"skills\",\"agentPresets\"],\"listen\":{\"llm/chunk-ready\":1,\"tools/settled\":2}}"
)
.as_bytes();

/// The durable abort-cause taxonomy (dsh agent.ts `abortedCancelCause`):
/// the four shapes a cancel cause takes on the session log. The wire
/// authority is the fr-session slice A/B event vocabulary.
pub use fr_wire::event::CancelCause;

/// One queued inbound command. Durable application — the inbox splice via
/// [`crate::inbox::plan_splice`], its persistence, abort-latch arming —
/// belongs to the session's loop thread; the shell only enqueues.
#[derive(Debug, Clone, PartialEq)]
pub enum InboundCommand {
    /// An input headed for an inbox queue; `wakeup` mirrors dsh `send`'s
    /// flag (steer and followup wake the driver, inject does not).
    Input {
        /// Which inbox queue the input targets.
        target: InboxTarget,
        /// The queued user message.
        message: Message,
        /// Whether the entry wakes the driver.
        wakeup: bool,
    },
    /// A cancellation request.
    Cancel {
        /// The durable cause taxonomy value.
        cause: CancelCause,
        /// Whether pending inbox work survives the cancel.
        keep_inbox: bool,
    },
    /// The remote maintenance window's convergence rider (the wire face
    /// of dsh `runMaintenance`'s `finally`): the window is already closed
    /// shell-side; the driver commits the idle phase and replays a
    /// latched wake. A no-op when the window closed before the driver
    /// ever mirrored it.
    MaintenanceEnd,
    /// Mutate one still-pending inbox occurrence (the dsh
    /// `agent.inbox.replace` / `remove` closure face): the loop thread
    /// applies the durable splice, since only it folds the inbox.
    Mutate {
        /// The queued occurrence identity.
        item_id: fr_wire::ids::MessageId,
        /// The requested mutation.
        action: InboxMutateAction,
    },
}

/// Why the loop's retry-backoff park ended (the `wait_retry_backoff`
/// outcome: the dsh `cancellableDelay` boolean widened to its three
/// sources).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryWait {
    /// The scheduled delay elapsed.
    Deadline,
    /// A queued cancel command was peeked.
    Aborted,
    /// The shell requested shutdown.
    Shutdown,
}

/// The per-session mailbox shared between the host-facing shell and the
/// session's loop thread.
///
/// One lock pairs with one wake condition, so inbound commands and stream
/// notifications share a single wait point.
#[derive(Debug)]
pub struct SessionMailbox {
    /// The activation's outbound seam copy the driver thread uses for
    /// `require`/`emit` (handed over at creation; `Copy`).
    outbound: Outbound,
    /// The loop's status snapshot the query face reads (decision 46); the
    /// driver's phase machine commits through this same shared cell, so
    /// the query face and the driver can never disagree.
    status: std::sync::Arc<crate::phase::StatusCell>,
    /// The inbox's pending-message count the query face folds: a message
    /// spliced into the inbox still awaits a turn boundary's claim, so the
    /// query answers Running until the loop claims it (the
    /// settlement-notice closing-message window — the driver draining the
    /// command clears the mailbox half of the fence before the claim).
    pending_inbox: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// Whether a cancel command is queued but not yet applied by the driver.
    /// Long synchronous listeners (automatic compaction) poll this through
    /// the status face; the driver clears it when it applies the cancel.
    cancel_pending: std::sync::atomic::AtomicBool,
    /// The declared agent route (dsh `AgentOptions.provider`/`.model`,
    /// fixed at construction): the query face's additive route fields
    /// (the 17f Q1 ruling). Re-created by a live `SET_OPTIONS` call.
    route: Mutex<Option<RouteFacts>>,
    /// The declared agent options for future turns (the M3 ACP
    /// `SET_OPTIONS` face); the driver reads this per request.
    declared: Mutex<AgentOptions>,
    /// The current turn's pinned selection (the M3 ACP follow-up
    /// selection carrier): `(turn, options)` overrides `declared` while
    /// that exact turn runs.
    turn_selection: Mutex<Option<(u64, AgentOptions)>>,
    /// Admitted-but-unclaimed message selections, keyed by message id
    /// (pinned at claim, released at turn end).
    pending_selections: Mutex<HashMap<String, AgentOptions>>,
    /// The remote maintenance window (the wire face of dsh
    /// `runMaintenance`): the shell's begin/poll/end faces and the
    /// driver's cancel arm share this one marker, and the driver mirrors
    /// it into its phase machine at its park points.
    window: Mutex<Option<WindowState>>,
    /// The transition mutex: the serialization domain shared by
    /// `maintenance_begin` (busy check + window insert) and the driver's
    /// idle-to-running commit (window mirror + phase commit). Holding it
    /// across both halves is what makes the admission atomic — without
    /// it, a turn starting between the status read and the window insert
    /// would run beside an open window and both sides would pass their
    /// checks (the dsh busy contract would break). Lock order: this
    /// mutex is always the outermost lock; `window` and `inner` may be
    /// taken while it is held, never the reverse.
    transition: Mutex<()>,
    inner: Mutex<MailboxInner>,
    wake: Condvar,
}

/// The declared route facts (dsh `agent.options`; both `None`-able —
/// empty means "not declared").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteFacts {
    /// The provider route key.
    pub provider: Option<String>,
    /// The model id.
    pub model: Option<String>,
}

/// One live model-selection update (the M3 ACP `SET_OPTIONS` face and the
/// follow-up selection carrier); absent fields stay unchanged.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteSelection {
    /// The provider route key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// The model id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The adapter-owned reasoning effort.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<fr_wire::ReasoningEffortId>,
}

/// One open maintenance window: the capability token the remote job
/// echoes back, plus the abort flag the driver's cancel arm sets.
#[derive(Debug, Clone, PartialEq, Eq)]
struct WindowState {
    token: String,
    aborted: bool,
}

#[derive(Debug)]
struct MailboxInner {
    commands: VecDeque<InboundCommand>,
    /// Commands popped but whose durable application has not finished
    /// (the driver's one-at-a-time application). The status query face
    /// folds this into Running: wholesale draining before applying left
    /// a window where scheduled work was invisible to the whenIdle
    /// fence — the runner then tore the agent down under a queued
    /// settlement-notice turn (the `acp_delegate` closing-message race).
    applying: usize,
    /// The one-bit pending wake (Q84-B2): a signal that "a data source
    /// the driver polls has new facts", never a fact cache. Producers
    /// set it; `wait_step` consumes it one-shot, so a stale wake costs
    /// exactly one extra poll of the authoritative sources and never a
    /// busy loop.
    pending_wake: bool,
    shutdown: bool,
}

impl SessionMailbox {
    fn new(outbound: Outbound) -> Self {
        Self {
            outbound,
            status: std::sync::Arc::new(crate::phase::StatusCell::new()),
            pending_inbox: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            cancel_pending: std::sync::atomic::AtomicBool::new(false),
            route: Mutex::new(None),
            declared: Mutex::new(AgentOptions::default()),
            turn_selection: Mutex::new(None),
            pending_selections: Mutex::new(HashMap::new()),
            window: Mutex::new(None),
            transition: Mutex::new(()),
            inner: Mutex::new(MailboxInner {
                commands: VecDeque::new(),
                applying: 0,
                pending_wake: false,
                shutdown: false,
            }),
            wake: Condvar::new(),
        }
    }

    /// Returns the session driver's outbound seam copy.
    #[must_use]
    pub const fn outbound(&self) -> Outbound {
        self.outbound
    }

    /// The shared status snapshot the driver's phase machine commits
    /// through (the query face reads the same cell).
    #[must_use]
    pub fn status_cell(&self) -> std::sync::Arc<crate::phase::StatusCell> {
        std::sync::Arc::clone(&self.status)
    }

    /// Reads the loop's status snapshot (the query face's answer).
    #[must_use]
    pub fn status(&self) -> crate::phase::AgentStatus {
        self.status.load()
    }

    /// The shared pending-inbox counter the query face folds (the loop
    /// inbox publishes splice deltas through it).
    #[must_use]
    pub fn pending_inbox_handle(&self) -> std::sync::Arc<std::sync::atomic::AtomicUsize> {
        std::sync::Arc::clone(&self.pending_inbox)
    }

    /// Whether the inbox holds messages awaiting a turn boundary's claim.
    #[must_use]
    pub fn pending_inbox(&self) -> bool {
        self.pending_inbox
            .load(std::sync::atomic::Ordering::Acquire)
            > 0
    }

    /// Marks a cancel command as queued awaiting the driver's application.
    pub fn mark_cancel_pending(&self) {
        self.cancel_pending
            .store(true, std::sync::atomic::Ordering::Release);
    }

    /// Whether a cancel command is queued awaiting application.
    #[must_use]
    pub fn cancel_pending(&self) -> bool {
        self.cancel_pending
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// Clears the queued-cancel marker once the driver applies the cancel or
    /// a fresh turn arms a new latch.
    pub fn clear_cancel_pending(&self) {
        self.cancel_pending
            .store(false, std::sync::atomic::Ordering::Release);
    }

    /// Whether inbound commands sit undrained (enqueued, not yet applied
    /// loop-side). The query face folds this into its answer: a queued
    /// command is scheduled work, and the dsh whenIdle contract resolves
    /// only once scheduled work drains — the synchronous fence the
    /// headless runner's completion probe reads.
    ///
    /// # Panics
    ///
    /// Panics if the mailbox lock is poisoned (a holder panicked).
    #[must_use]
    pub fn has_commands(&self) -> bool {
        let inner = self.inner.lock().expect("mailbox lock poisoned");
        !inner.commands.is_empty() || inner.applying > 0
    }

    /// Pops one queued command, marking it in-flight until the matching
    /// [`Self::command_applied`]: the status query face keeps folding
    /// Running while the popped command's durable effect (a followup
    /// splice, a cancel) has not committed, so the whenIdle fence never
    /// observes scheduled work as drained mid-handoff.
    ///
    /// # Panics
    ///
    /// Panics if the mailbox lock is poisoned (a holder panicked).
    pub fn pop_command(&self) -> Option<InboundCommand> {
        let command = {
            let mut inner = self.inner.lock().expect("mailbox lock poisoned");
            let command = inner.commands.pop_front()?;
            inner.applying += 1;
            command
        };
        Some(command)
    }

    /// Clears one in-flight command slot after its durable application
    /// finished (success or failure).
    ///
    /// # Panics
    ///
    /// Panics if the mailbox lock is poisoned (a holder panicked).
    pub fn command_applied(&self) {
        let mut inner = self.inner.lock().expect("mailbox lock poisoned");
        inner.applying = inner.applying.saturating_sub(1);
    }

    /// Publishes the declared agent route (dsh `AgentOptions`, fixed at
    /// construction): the first write wins and later writes are ignored,
    /// so a re-creation cannot reconfigure a live agent.
    ///
    /// # Panics
    ///
    /// Panics if a shared lock is poisoned (a holder panicked).
    pub fn set_route(&self, provider: Option<String>, model: Option<String>) {
        let mut route = self.route.lock().expect("route lock poisoned");
        if route.is_none() {
            *route = Some(RouteFacts { provider, model });
        }
    }

    /// Reads the declared route (the query face's additive fields).
    #[must_use]
    ///
    /// # Panics
    ///
    /// Panics if a shared lock is poisoned (a holder panicked).
    pub fn route(&self) -> Option<RouteFacts> {
        self.route.lock().expect("route lock poisoned").clone()
    }

    /// Replaces the declared options for future turns (the create/resume
    /// initialization and the M3 ACP `SET_OPTIONS` face).
    ///
    /// # Panics
    ///
    /// Panics if the shared lock is poisoned (a holder panicked).
    pub fn set_declared_options(&self, options: AgentOptions) {
        *self
            .declared
            .lock()
            .expect("declared options lock poisoned") = options;
    }

    /// Reads the declared options for future turns.
    ///
    /// # Panics
    ///
    /// Panics if the shared lock is poisoned (a holder panicked).
    #[must_use]
    pub fn declared_options(&self) -> AgentOptions {
        self.declared
            .lock()
            .expect("declared options lock poisoned")
            .clone()
    }

    /// Applies one live `SET_OPTIONS` selection: present fields replace
    /// the declared values, absent fields stay (the dsh
    /// `set_config_option` single-field mutation), and the query route
    /// facts follow.
    ///
    /// # Panics
    ///
    /// Panics if a shared lock is poisoned (a holder panicked).
    pub fn apply_selection(&self, selection: &RouteSelection) {
        let mut options = self
            .declared
            .lock()
            .expect("declared options lock poisoned");
        if let Some(provider) = &selection.provider {
            options.provider = Some(provider.clone());
        }
        if let Some(model) = &selection.model {
            options.model = Some(model.clone());
        }
        if let Some(effort) = &selection.reasoning_effort {
            options.reasoning_effort = Some(effort.clone());
        }
        let mut route = self.route.lock().expect("route lock poisoned");
        *route = Some(RouteFacts {
            provider: options.provider.clone(),
            model: options.model.clone(),
        });
    }

    /// Queues one admitted message's pinned selection (the follow-up
    /// selection carrier); the driver pins it when it claims the message.
    ///
    /// # Panics
    ///
    /// Panics if the shared lock is poisoned (a holder panicked).
    pub fn queue_selection(&self, message_id: &str, selection: AgentOptions) {
        self.pending_selections
            .lock()
            .expect("pending selections lock poisoned")
            .insert(message_id.to_owned(), selection);
    }

    /// Pins the claimed batch's queued selection for one turn; the first
    /// queued member wins (the ACP one-prompt contract).
    ///
    /// # Panics
    ///
    /// Panics if a shared lock is poisoned (a holder panicked).
    pub fn pin_selection(&self, turn: u64, claimed: &[Message]) {
        let mut pending = self
            .pending_selections
            .lock()
            .expect("pending selections lock poisoned");
        let mut pinned = None;
        for message in claimed {
            let Some(id) = crate::inbox::message_id(message) else {
                continue;
            };
            if let Some(selection) = pending.remove(id.as_str()) {
                pinned = Some(selection);
                break;
            }
        }
        drop(pending);
        if let Some(selection) = pinned {
            *self
                .turn_selection
                .lock()
                .expect("turn selection lock poisoned") = Some((turn, selection));
        }
    }

    /// The selection pinned for one exact turn, when one is active.
    ///
    /// # Panics
    ///
    /// Panics if the shared lock is poisoned (a holder panicked).
    #[must_use]
    pub fn pinned_selection(&self, turn: u64) -> Option<AgentOptions> {
        self.turn_selection
            .lock()
            .expect("turn selection lock poisoned")
            .as_ref()
            .filter(|(pinned_turn, _)| *pinned_turn == turn)
            .map(|(_, selection)| selection.clone())
    }

    /// Releases the pinned selection once its turn ends.
    ///
    /// # Panics
    ///
    /// Panics if the shared lock is poisoned (a holder panicked).
    pub fn release_turn_selection(&self, turn: u64) {
        let mut pinned = self
            .turn_selection
            .lock()
            .expect("turn selection lock poisoned");
        if pinned
            .as_ref()
            .is_some_and(|(pinned_turn, _)| *pinned_turn == turn)
        {
            *pinned = None;
        }
    }

    /// Opens the remote maintenance window (the dsh `runMaintenance`
    /// busy check): refuses while a turn runs (the shared status cell)
    /// or another window (in-process or remote) is open, then mints the
    /// capability token the remote job echoes back. The driver mirrors
    /// the window into its phase machine at its next park point.
    ///
    /// The busy check and the window insert run under the transition
    /// mutex, the same domain the driver's idle-to-running commit takes:
    /// "see an idle status, open a window" and "see an empty window,
    /// commit running" are therefore atomic against each other and can
    /// never interleave into a running turn beside an open window.
    ///
    /// # Errors
    ///
    /// Returns the verbatim dsh busy rejection when work is active.
    ///
    /// # Panics
    ///
    /// Panics if a shared lock is poisoned (a holder panicked).
    pub fn maintenance_begin(&self, session_id: &str) -> Result<String, String> {
        let _transition = self.transition.lock().expect("transition lock poisoned");
        if self.status() == crate::phase::AgentStatus::Running {
            return Err(format!("agent \"{session_id}\" already has active work"));
        }
        let mut window = self.window.lock().expect("window lock poisoned");
        if window.is_some() {
            return Err(format!("agent \"{session_id}\" already has active work"));
        }
        let token = uuid::Uuid::new_v4().to_string();
        *window = Some(WindowState {
            token: token.clone(),
            aborted: false,
        });
        drop(window);
        Ok(token)
    }

    /// Answers the window's abort flag (the wire face of the dsh job's
    /// `AbortSignal`): the driver's cancel arm sets it mid-window.
    ///
    /// # Errors
    ///
    /// Returns a rejection for an unknown or stale token.
    ///
    /// # Panics
    ///
    /// Panics if a shared lock is poisoned (a holder panicked).
    pub fn maintenance_poll(&self, token: &str) -> Result<bool, String> {
        let window = self.window.lock().expect("window lock poisoned");
        match window.as_ref() {
            Some(state) if state.token == token => Ok(state.aborted),
            _ => Err("no matching maintenance window".to_owned()),
        }
    }

    /// Closes the window shell-side and reports whether the closer owns
    /// it (the convergence command still follows: the driver commits the
    /// idle phase and replays a latched wake).
    ///
    /// # Errors
    ///
    /// Returns a rejection for an unknown or stale token.
    ///
    /// # Panics
    ///
    /// Panics if a shared lock is poisoned (a holder panicked).
    pub fn maintenance_end(&self, token: &str) -> Result<(), String> {
        let mut window = self.window.lock().expect("window lock poisoned");
        match window.as_ref() {
            Some(state) if state.token == token => {
                *window = None;
                drop(window);
                Ok(())
            }
            _ => {
                drop(window);
                Err("no matching maintenance window".to_owned())
            }
        }
    }

    /// Whether a maintenance window is open (the driver's mirror guard).
    #[must_use]
    ///
    /// # Panics
    ///
    /// Panics if a shared lock is poisoned (a holder panicked).
    pub fn window_active(&self) -> bool {
        self.window.lock().expect("window lock poisoned").is_some()
    }

    /// Arms the window's abort flag (the driver's cancel arm; the dsh
    /// signal's mid-flight face — the remote job's poll observes it).
    ///
    /// # Panics
    ///
    /// Panics if a shared lock is poisoned (a holder panicked).
    pub fn mark_window_aborted(&self) {
        if let Some(state) = self.window.lock().expect("window lock poisoned").as_mut() {
            state.aborted = true;
        }
    }

    /// Queues one inbound command and wakes a parked driver.
    ///
    /// Every command notifies: the queue is drained by the driver thread,
    /// so a command that lands while that thread is parked inside
    /// `wait_idle` is never consumed unless the wait ends. A waking input
    /// additionally opens a turn (`kick_pending`); a non-waking injection
    /// (dsh `inject`) does not — the driver consumes it through
    /// `apply_commands` and parks again, which is the dsh `inject`
    /// contract ("never initiates driver activity") expressed over a
    /// queue instead of dsh's synchronous inbox write. A cancel must wake
    /// too because the abort latch is applied loop-side in this
    /// architecture, unlike dsh's synchronous signal (Q79-A structural
    /// consequence).
    ///
    /// # Panics
    ///
    /// Panics if the mailbox lock is poisoned (a holder panicked).
    pub fn enqueue(&self, command: InboundCommand) {
        {
            let mut inner = self.inner.lock().expect("mailbox lock poisoned");
            inner.commands.push_back(command);
        }
        self.wake.notify_all();
    }

    /// Raises the session's one-bit pending wake (a `llm/chunk-ready`
    /// announced itself: a buffered batch may now be drainable).
    /// Ordering, duplication, and loss are all harmless (Q84-B2).
    ///
    /// # Panics
    ///
    /// Panics if the mailbox lock is poisoned (a holder panicked).
    pub fn notify_chunks(&self) {
        self.notify_wake();
    }

    /// Raises the session's one-bit pending wake (a dispatched tool call
    /// settled: a polled dispatch may now have its outcome).
    ///
    /// # Panics
    ///
    /// Panics if the mailbox lock is poisoned (a holder panicked).
    pub fn notify_tool_settled(&self) {
        self.notify_wake();
    }

    /// Raises the one-bit pending wake and wakes the parked driver.
    ///
    /// # Panics
    ///
    /// Panics if the mailbox lock is poisoned (a holder panicked).
    fn notify_wake(&self) {
        {
            let mut inner = self.inner.lock().expect("mailbox lock poisoned");
            inner.pending_wake = true;
        }
        self.wake.notify_all();
    }

    /// Marks the mailbox shut down and wakes the driver so it can exit;
    /// `teardown` broadcasts this to every session before joining.
    ///
    /// # Panics
    ///
    /// Panics if the mailbox lock is poisoned (a holder panicked).
    pub fn request_shutdown(&self) {
        {
            let mut inner = self.inner.lock().expect("mailbox lock poisoned");
            inner.shutdown = true;
        }
        self.wake.notify_all();
    }

    /// Takes every queued command, in enqueue order.
    ///
    /// # Panics
    ///
    /// Panics if the mailbox lock is poisoned (a holder panicked).
    pub fn drain_commands(&self) -> Vec<InboundCommand> {
        let mut inner = self.inner.lock().expect("mailbox lock poisoned");
        inner.commands.drain(..).collect()
    }

    /// Absorbs a pending wake without acting on it (the idle driver
    /// consumes no notifications — Q84-B2 loss is harmless). Returns
    /// whether a wake was pending.
    ///
    /// # Panics
    ///
    /// Panics if the mailbox lock is poisoned (a holder panicked).
    pub fn absorb_wake(&self) -> bool {
        let mut inner = self.inner.lock().expect("mailbox lock poisoned");
        std::mem::replace(&mut inner.pending_wake, false)
    }

    /// Parks the calling driver thread until an inbound command or the
    /// shutdown flag arrives (the idle wait point). A stray notification
    /// wakes the thread, which finds no command and parks again — the
    /// pending wake bit is not a wait-idle condition; the run loop
    /// absorbs strays at the idle boundary (Q84-B2 loss is harmless).
    ///
    /// # Panics
    ///
    /// Panics if the mailbox lock is poisoned (a holder panicked).
    pub fn wait_idle(&self) {
        let mut inner = self.inner.lock().expect("mailbox lock poisoned");
        while inner.commands.is_empty() && !inner.shutdown {
            inner = self.wake.wait(inner).expect("mailbox wait");
        }
        drop(inner);
    }

    /// Parks the calling driver thread until any wake source arrives — a
    /// command, the one-bit pending wake, or the shutdown flag (the
    /// in-step wait point: chunk batches, tool settlements, and cancels
    /// all proceed). The wake bit is consumed one-shot on exit: a stale
    /// wake costs the loop exactly one extra poll of its authoritative
    /// data sources, never a busy spin.
    ///
    /// # Panics
    ///
    /// Panics if the mailbox lock is poisoned (a holder panicked).
    pub fn wait_step(&self) {
        let mut inner = self.inner.lock().expect("mailbox lock poisoned");
        while !inner.pending_wake && inner.commands.is_empty() && !inner.shutdown {
            inner = self.wake.wait(inner).expect("mailbox wait");
        }
        inner.pending_wake = false;
        drop(inner);
    }

    /// Parks the calling driver thread until the retry-backoff deadline,
    /// a queued cancel command, or the shutdown flag (the loop-side twin
    /// of the dsh `cancellableDelay`: the two-stage carrier keeps the
    /// wait on the loop thread, so cancel breaks through immediately).
    /// Commands are peeked, never consumed — the run loop applies them
    /// after the wait ends. Stray notifications (chunk wakes with no
    /// in-flight stream) re-arm the remaining wait.
    ///
    /// # Panics
    ///
    /// Panics if the mailbox lock is poisoned (a holder panicked).
    pub fn wait_retry_backoff(&self, deadline: std::time::Instant) -> RetryWait {
        let mut inner = self.inner.lock().expect("mailbox lock poisoned");
        loop {
            if inner
                .commands
                .iter()
                .any(|command| matches!(command, InboundCommand::Cancel { .. }))
            {
                return RetryWait::Aborted;
            }
            if inner.shutdown {
                return RetryWait::Shutdown;
            }
            let now = std::time::Instant::now();
            if now >= deadline {
                return RetryWait::Deadline;
            }
            let (guard, _timed_out) = self
                .wake
                .wait_timeout(inner, deadline - now)
                .expect("mailbox wait");
            inner = guard;
        }
    }

    /// Runs one step with the transition mutex held — the serialization
    /// domain shared with `maintenance_begin`. The driver's idle-to-running
    /// commit takes this so its "mirror the window, then commit running"
    /// half is atomic against "check the status, then open the window";
    /// the only work under the mutex is an atomic cell write and the
    /// phase commit's fire-and-forget status emit (decision 46: emit
    /// never blocks).
    ///
    /// # Panics
    ///
    /// Panics if the transition lock is poisoned (a holder panicked).
    pub fn with_turn_transition<R>(&self, step: impl FnOnce() -> R) -> R {
        let _transition = self.transition.lock().expect("transition lock poisoned");
        step()
    }

    /// Reports whether shutdown was requested.
    ///
    /// # Panics
    ///
    /// Panics if the mailbox lock is poisoned (a holder panicked).
    pub fn is_shutdown(&self) -> bool {
        self.inner.lock().expect("mailbox lock poisoned").shutdown
    }
}

/// The activation-scoped session registry: the copied vtable (as an
/// [`Outbound`] seam) plus one mailbox per session.
///
/// The shell creates a mailbox on first contact; the driver thread
/// attaches through the same helper when the session starts, so both
/// sides share one queue per session and every mailbox carries the same
/// outbound seam.
#[derive(Debug)]
pub struct SessionMap {
    outbound: Outbound,
    sessions: Mutex<HashMap<String, Arc<SessionMailbox>>>,
}

impl SessionMap {
    /// Builds the registry for one activation.
    #[must_use]
    pub fn new(outbound: Outbound) -> Self {
        Self {
            outbound,
            sessions: Mutex::new(HashMap::new()),
        }
    }

    /// Raises the one-bit tool-settle wake on every session mailbox. The
    /// `tools/settled` event carries only the settling call's token — no
    /// session routing — and the on-event fast path never calls
    /// `require` (decision 46), so the wake fans out: a driver without
    /// pending settlements absorbs it with one empty poll of its own
    /// settlement queue and parks again (Q84-B2: duplication and loss
    /// are harmless for a one-bit wake).
    ///
    /// # Panics
    ///
    /// Panics if the session map lock is poisoned (a holder panicked).
    pub fn notify_tool_settled(&self) {
        let sessions = self.sessions.lock().expect("session map lock poisoned");
        for mailbox in sessions.values() {
            mailbox.notify_tool_settled();
        }
    }
}

/// Returns the session's mailbox, creating it (seeded with the
/// activation's outbound seam) on first contact.
///
/// # Panics
///
/// Panics if the session map lock is poisoned (a holder panicked).
pub fn session_mailbox(map: &SessionMap, session_id: &str) -> Arc<SessionMailbox> {
    let mut sessions = map.sessions.lock().expect("session map lock poisoned");
    let mailbox = Arc::clone(
        sessions
            .entry(session_id.to_owned())
            .or_insert_with(|| Arc::new(SessionMailbox::new(map.outbound))),
    );
    drop(sessions);
    mailbox
}

/// `send` payload: full control over target and wake (dsh `send`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SendRequest {
    session_id: String,
    message: Message,
    target: InboxTarget,
    wakeup: bool,
}

/// `steer` / `inject` / `followup` payload: the entry fixes target and
/// wake (dsh: steer = next-step + wake, inject = next-step + no wake,
/// followup = next-turn + wake).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MessageRequest {
    session_id: String,
    message: Message,
    /// The pinned selection admitted with this message (the M3 ACP
    /// follow-up carrier); absent for ordinary queueing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    selection: Option<RouteSelection>,
}

/// `cancel` payload (dsh `cancel(cause, { keepInbox })`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CancelRequest {
    session_id: String,
    cause: CancelCause,
    #[serde(default)]
    keep_inbox: bool,
}

/// `status` payload (the decision-46 query face).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StatusRequest {
    session_id: String,
}

/// `set-options` payload (the M3 ACP live model-control face): the
/// selection fields replace the declared values they name.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetOptionsRequest {
    session_id: String,
    #[serde(flatten)]
    selection: RouteSelection,
}

/// `maintenance-begin` payload (the remote job's window admission).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionRequest {
    session_id: String,
}

/// `live-set` payload: the batch liveness candidacy list.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LiveSetRequest {
    session_ids: Vec<String>,
}

/// `maintenance-poll` / `maintenance-end` payload: the window's
/// capability token echo.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WindowRequest {
    session_id: String,
    token: String,
}

/// `inbox-mutate` payload: one queued occurrence and the requested
/// mutation (the dsh `agent.inbox.replace` / `remove` / `steer` closure
/// face projected onto the wire).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InboxMutateRequest {
    session_id: String,
    item_id: fr_wire::ids::MessageId,
    action: InboxMutateAction,
}

/// One requested mutation on a still-pending inbox occurrence.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum InboxMutateAction {
    /// Replace the occurrence's content with these blocks.
    Edit {
        /// The replacement content blocks.
        content: Vec<fr_wire::content::ContentBlock>,
    },
    /// Drop the occurrence out of the queue.
    Remove,
    /// Move one next-turn occurrence to the running turn's next-step queue.
    Steer,
}

/// `create` payload (the dsh `agents.create` wire projection; the route
/// fields are the Q9A ruling — the four dsh `agentOptions` fields; the
/// `meta`/`seed`/`inheritedEventCount` fields are the Phase 19 subagent
/// child-creation projection).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateRequest {
    session_id: String,
    cwd: String,
    #[serde(default)]
    meta: Option<serde_json::Value>,
    #[serde(default)]
    seed: Option<Vec<serde_json::Value>>,
    #[serde(default)]
    inherited_event_count: Option<u64>,
    provider: Option<String>,
    model: Option<String>,
    reasoning_effort: Option<fr_wire::ReasoningEffortId>,
    max_tokens: Option<u64>,
}

/// `resume` payload (the dsh `agents.resume` wire projection; the route
/// fields are the Q9A ruling — the four dsh `agentOptions` fields).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResumeRequest {
    session_id: String,
    provider: Option<String>,
    model: Option<String>,
    reasoning_effort: Option<fr_wire::ReasoningEffortId>,
    max_tokens: Option<u64>,
}

fn parse<T: serde::de::DeserializeOwned>(payload: &[u8], entry: &str) -> Result<T, String> {
    serde_json::from_slice(payload).map_err(|error| format!("{entry} payload is invalid: {error}"))
}

/// Queues one follow-up input and its admitted selection pin (the M3
/// ACP follow-up selection carrier).
fn enqueue_followup(sessions: &SessionMap, request: &MessageRequest) {
    // The queue-turn claim (the dsh whenIdle contract, scoped to the
    // followup face — the settlement notice's delivery carrier): a
    // followup is a MUST-RUN turn, so the published status flips to
    // Running before the enqueue returns and the headless runner's
    // synchronous completion fence can never read Idle over the queued
    // turn's drain window (the acp_delegate closing-message flake).
    // Steering/inject keep their semantics; maintenance admission only
    // sees the claim from a genuinely queued user turn.
    let mailbox = session_mailbox(sessions, &request.session_id);
    if let Some(selection) = &request.selection
        && let Some(id) = crate::inbox::message_id(&request.message)
    {
        mailbox.queue_selection(
            id.as_str(),
            AgentOptions {
                provider: selection.provider.clone(),
                model: selection.model.clone(),
                reasoning_effort: selection.reasoning_effort.clone(),
                max_tokens: None,
            },
        );
    }
    mailbox.enqueue(InboundCommand::Input {
        target: InboxTarget::NextTurn,
        message: request.message.clone(),
        wakeup: true,
    });
}

/// Builds the `status` reply for one session.
///
/// Scheduled work folds into Running on both legs: an undrained inbound
/// command awaits the driver's wake (the dsh whenIdle contract — resolve
/// only on drained work), and a message already spliced into the inbox
/// awaits a turn boundary's claim — the window between the driver draining
/// the command and the claim is exactly the settlement-notice
/// closing-message race the whenIdle fence must cover. `cancelPending` is
/// the additive read the compaction abort probe polls.
fn status_reply(sessions: &SessionMap, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: StatusRequest = parse(payload, "status")?;
    let mailbox = session_mailbox(sessions, &request.session_id);
    let published = mailbox.status();
    let status = if mailbox.has_commands() || mailbox.pending_inbox() {
        crate::phase::AgentStatus::Running
    } else {
        published
    };
    let route = mailbox.route();
    let mut reply = serde_json::json!({ "status": status });
    if mailbox.cancel_pending() {
        reply["cancelPending"] = serde_json::Value::Bool(true);
    }
    if let Some(route) = route {
        // Additive route fields (the 17f Q1 ruling): the dsh summarizer
        // reads `agent.options` as its third target fallback; `None` stays
        // absent (the dsh `undefined`).
        if let Some(provider) = route.provider {
            reply["provider"] = serde_json::Value::String(provider);
        }
        if let Some(model) = route.model {
            reply["model"] = serde_json::Value::String(model);
        }
    }
    Ok(serde_json::to_vec(&reply).unwrap_or_default())
}

/// Applies one live selection to a registered session (the M3 ACP
/// `SET_OPTIONS` arm); unknown sessions refuse without minting a mailbox.
fn set_options(sessions: &SessionMap, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: SetOptionsRequest = parse(payload, "set-options")?;
    let mailbox = {
        sessions
            .sessions
            .lock()
            .expect("session map lock poisoned")
            .get(&request.session_id)
            .cloned()
    };
    let Some(mailbox) = mailbox else {
        return Err(format!(
            "agent \"{}\" is not registered",
            request.session_id
        ));
    };
    mailbox.apply_selection(&request.selection);
    Ok(serde_json::to_vec(&serde_json::json!({})).unwrap_or_default())
}

/// Serves one agent-service method invocation locally: a pure
/// (JSON-in, JSON-out) function over the session map so the shell
/// surface stays testable.
///
/// The `call` entry reaches this through the routed dispatch face, which
/// first resolves the role and realm for session-scoped methods (the
/// 18e `fiber_realm` ruling).
///
/// # Errors
///
/// Returns the failure text the host surfaces as `STATUS_FAILED`.
///
/// # Panics
///
/// Panics if the session map lock is poisoned by a concurrent panic.
pub fn dispatch(method: u32, payload: &[u8], sessions: &SessionMap) -> Result<Vec<u8>, String> {
    match method {
        METHOD_SEND => {
            let request: SendRequest = parse(payload, "send")?;
            session_mailbox(sessions, &request.session_id).enqueue(InboundCommand::Input {
                target: request.target,
                message: request.message,
                wakeup: request.wakeup,
            });
        }
        METHOD_STEER => {
            let request: MessageRequest = parse(payload, "steer")?;
            session_mailbox(sessions, &request.session_id).enqueue(InboundCommand::Input {
                target: InboxTarget::NextStep,
                message: request.message,
                wakeup: true,
            });
        }
        METHOD_INJECT => {
            let request: MessageRequest = parse(payload, "inject")?;
            session_mailbox(sessions, &request.session_id).enqueue(InboundCommand::Input {
                target: InboxTarget::NextStep,
                message: request.message,
                wakeup: false,
            });
        }
        METHOD_FOLLOWUP => {
            let request: MessageRequest = parse(payload, "followup")?;
            enqueue_followup(sessions, &request);
        }
        METHOD_CANCEL => {
            let request: CancelRequest = parse(payload, "cancel")?;
            let mailbox = session_mailbox(sessions, &request.session_id);
            mailbox.mark_cancel_pending();
            mailbox.enqueue(InboundCommand::Cancel {
                cause: request.cause,
                keep_inbox: request.keep_inbox,
            });
        }
        METHOD_DESCRIBE => {
            return Ok(serde_json::to_vec(&serde_json::json!({
                "name": PLUGIN_NAME,
                "service": SERVICE_NAME,
                "injects": [
                    "llm", "tools", "system-prompt", "session-persistence",
                    "session-projections", "skills", "agentPresets"
                ],
                "abiVersion": ABI_VERSION,
            }))
            .unwrap_or_default());
        }
        METHOD_SET_OPTIONS => {
            return set_options(sessions, payload);
        }
        METHOD_STATUS => {
            return status_reply(sessions, payload);
        }
        METHOD_MAINTENANCE_BEGIN => {
            let request: SessionRequest = parse(payload, "maintenance-begin")?;
            let token = session_mailbox(sessions, &request.session_id)
                .maintenance_begin(&request.session_id)?;
            return Ok(
                serde_json::to_vec(&serde_json::json!({ "token": token })).unwrap_or_default()
            );
        }
        METHOD_MAINTENANCE_POLL => {
            let request: WindowRequest = parse(payload, "maintenance-poll")?;
            let aborted =
                session_mailbox(sessions, &request.session_id).maintenance_poll(&request.token)?;
            return Ok(
                serde_json::to_vec(&serde_json::json!({ "aborted": aborted })).unwrap_or_default(),
            );
        }
        METHOD_MAINTENANCE_END => {
            let request: WindowRequest = parse(payload, "maintenance-end")?;
            let mailbox = session_mailbox(sessions, &request.session_id);
            mailbox.maintenance_end(&request.token)?;
            mailbox.enqueue(InboundCommand::MaintenanceEnd);
        }
        METHOD_INBOX_MUTATE => return inbox_mutate(sessions, payload),
        _ => return Err(format!("unknown agent method {method}")),
    }
    Ok(serde_json::to_vec(&serde_json::json!({ "queued": true })).unwrap_or_default())
}

/// Mutates one still-pending inbox occurrence (the dsh
/// `agent.inbox.replace` / `remove` closure face): consult the folded
/// `inbox` projection to decide whether the id still pends (a stale id
/// answers `{accepted:false, found:false}` and enqueues nothing), then
/// hand the durable splice to the loop thread.
fn inbox_mutate(sessions: &SessionMap, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: InboxMutateRequest = parse(payload, "inbox-mutate")?;
    let found = inbox_holds(sessions, &request.session_id, &request.item_id);
    if !found {
        return serde_json::to_vec(&serde_json::json!({ "accepted": false, "found": false }))
            .map_err(|error| format!("inbox-mutate reply encode: {error}"));
    }
    if request.action == InboxMutateAction::Steer {
        let in_next_turn =
            inbox_queue_holds(sessions, &request.session_id, &request.item_id, "next-turn");
        let running = session_mailbox(sessions, &request.session_id).status()
            == crate::phase::AgentStatus::Running;
        if !in_next_turn || !running {
            return serde_json::to_vec(&serde_json::json!({
                "accepted": false, "found": true, "steerUnavailable": true,
            }))
            .map_err(|error| format!("inbox-mutate reply encode: {error}"));
        }
    }
    let mailbox = session_mailbox(sessions, &request.session_id);
    mailbox.enqueue(InboundCommand::Mutate {
        item_id: request.item_id,
        action: request.action,
    });
    serde_json::to_vec(&serde_json::json!({ "accepted": true, "found": true }))
        .map_err(|error| format!("inbox-mutate reply encode: {error}"))
}

fn inbox_queue_holds(
    sessions: &SessionMap,
    session_id: &str,
    item_id: &fr_wire::ids::MessageId,
    queue: &str,
) -> bool {
    let Ok(bytes) = serde_json::to_vec(&serde_json::json!({
        "id": session_id,
        "key": crate::inbox::PROJECTION_KEY,
    })) else {
        return false;
    };
    let Ok(reply) = sessions.outbound.require(
        fr_wire::services::session_projections::SERVICE_NAME,
        fr_wire::services::session_projections::METHOD_STATE_OF,
        &bytes,
    ) else {
        return false;
    };
    let Ok(document) = serde_json::from_slice::<serde_json::Value>(&reply) else {
        return false;
    };
    document
        .get("state")
        .and_then(|state| state.get(queue))
        .and_then(serde_json::Value::as_array)
        .is_some_and(|messages| {
            messages.iter().any(|message| {
                message.get("id").and_then(serde_json::Value::as_str) == Some(item_id.as_str())
            })
        })
}

/// Whether one message id still pends in the folded `inbox` projection.
///
/// The projection is the durable truth (it folds every committed splice),
/// so a mutation the caller retried after the occurrence was claimed or
/// removed answers `found:false` instead of enqueuing a no-op splice. A
/// projection read failure is treated as "not pending" (the caller's
/// `session/queue-item-not-found` is the safer answer than a silent
/// enqueue).
fn inbox_holds(sessions: &SessionMap, session_id: &str, item_id: &fr_wire::ids::MessageId) -> bool {
    ["next-turn", "next-step"]
        .iter()
        .any(|queue| inbox_queue_holds(sessions, session_id, item_id, queue))
}

/// Serves the lifecycle arms (`CREATE`/`RESUME`/`LIVE`/`REALM_ADOPT`).
///
/// These are the driver-spawning and role-adoption faces over the full
/// shell state; every other method returns `None` so the `call` entry
/// falls through to the session-routing quick face ([`dispatch_routed`]).
///
/// The role adoption lives here (the 18e `fiber_realm` ruling): the first
/// CREATE/RESUME adopts [`Role::Parent`] and runs the realm-spawn arm; a
/// [`Role::Child`] serves CREATE/RESUME on its local session map (the
/// parent routes the original call into the realm); the first
/// `METHOD_REALM_ADOPT` adopts [`Role::Child`].
///
/// # Errors
///
/// Returns the failure text the host surfaces as `STATUS_FAILED`.
fn dispatch_lifecycle(
    method: u32,
    payload: &[u8],
    state: &ShellState,
) -> Option<Result<Vec<u8>, String>> {
    match method {
        METHOD_CREATE => Some(match current_role(&state.shared) {
            Role::Child => create_session_driver(state, payload),
            _ => parent_lifecycle_arm(state, payload, LifecycleArm::Create),
        }),
        METHOD_RESUME => Some(match current_role(&state.shared) {
            Role::Child => resume_session_driver(state, payload),
            _ => parent_lifecycle_arm(state, payload, LifecycleArm::Resume),
        }),
        METHOD_LIVE => Some(live_probe(state, payload)),
        METHOD_LIVE_SET => Some(live_set(state, payload)),
        METHOD_REALM_ADOPT => Some(realm_adopt_handshake(state, payload)),
        METHOD_DISPOSE => Some(match current_role(&state.shared) {
            Role::Child => dispose_local_session(state, payload),
            _ => parent_dispose_arm(state, payload),
        }),
        METHOD_FOLD | METHOD_FOLD_INBOX | crate::model_selection::METHOD_FOLD_MODEL_SELECTION => {
            Some(crate::fold_endpoint::serve(method, payload))
        }
        METHOD_VIEW_INBOX => Some(crate::fold_endpoint::serve_view(payload)),
        crate::model_selection::METHOD_VIEW_MODEL_SELECTION => {
            Some(crate::fold_endpoint::serve_model_selection_view(payload))
        }
        _ => None,
    }
}

/// The entry name [`route_session_method`] parses under for one method.
///
/// Every session-scoped method the local arms serve must appear here: the
/// routing check runs before the local dispatch, so a missing arm sends the
/// call to the PARENT activation's local session map, which holds no driver
/// for a realm child and answers `agent "<id>" is not registered`. The
/// omission of `SET_OPTIONS` was exactly that defect (a web `selectModel`
/// answered "not registered" while the session was live), so the table lists
/// the full session-scoped face the local `SessionRequest`/`SetOptionsRequest`
/// decoding accepts.
const fn session_method_entry(method: u32) -> Option<&'static str> {
    Some(match method {
        METHOD_SEND => "send",
        METHOD_STEER => "steer",
        METHOD_INJECT => "inject",
        METHOD_FOLLOWUP => "followup",
        METHOD_CANCEL => "cancel",
        METHOD_STATUS => "status",
        METHOD_SET_OPTIONS => "set-options",
        METHOD_MAINTENANCE_BEGIN => "maintenance-begin",
        METHOD_MAINTENANCE_POLL => "maintenance-poll",
        METHOD_MAINTENANCE_END => "maintenance-end",
        METHOD_INBOX_MUTATE => "inbox-mutate",
        _ => return None,
    })
}

/// Reads the activation role (the adoption cell's only shared reader).
///
/// # Panics
///
/// Panics if the role lock is poisoned (a holder panicked).
fn current_role(shared: &Shared) -> Role {
    *shared.role.lock().expect("role lock poisoned")
}

/// Stores the adopted role after the arm's validation refused conflicts.
///
/// # Errors
///
/// Returns the adoption refusal (a role-defining call on an activation
/// that already adopted the other role).
fn adopt_role(shared: &Shared, current: Role, adopted: Role) -> Result<(), String> {
    let check = match adopted {
        Role::Parent => Role::adopt_for_lifecycle(current),
        Role::Child => Role::adopt_for_realm_handshake(current),
        Role::Undefined => unreachable!("Undefined is never an adoption target"),
    };
    match check {
        Ok(next) => {
            *shared.role.lock().expect("role lock poisoned") = next;
            Ok(())
        }
        Err(refusal) => Err(refusal),
    }
}

/// Which lifecycle arm the parent routes into the session realm after
/// the spawn handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LifecycleArm {
    /// The dsh `agents.create` face ([`METHOD_CREATE`]).
    Create,
    /// The dsh `agents.resume` face ([`METHOD_RESUME`]).
    Resume,
}

/// The parent's CREATE/RESUME arm (the 18e `fiber_realm` ruling): adopt
/// the [`Role::Parent`] role, guard the realm registry, resolve the own
/// artifact, then realm-spawn it into a fresh realm on a plugin-owned
/// thread, adopt the child over the wire, and route the original
/// lifecycle call into the realm. The reply is the child's reply (the
/// session-handle face is unchanged).
///
/// `realm_spawn` must originate on a plugin-owned thread — the host call
/// thread is a foreign entry. The scope-spawned worker is joined inside
/// this entry; that is safe because the child's `setup`, handshake, and
/// local lifecycle arms touch only global services (session-persistence
/// and friends), never this activation's `agent` face — the exact
/// condition the realm-partner example documents (the join would
/// deadlock only against a child that requires its spawner back).
///
/// # Errors
///
/// Returns the adoption, registry guard, artifact-resolution, spawn,
/// handshake, or routed-call refusal.
fn parent_lifecycle_arm(
    state: &ShellState,
    payload: &[u8],
    arm: LifecycleArm,
) -> Result<Vec<u8>, String> {
    let request: SessionRequest = parse(payload, arm.entry())?;
    drive_lifecycle(
        state.sessions.outbound,
        &state.shared,
        payload,
        arm,
        &request.session_id,
    )
}

/// The shared parent lifecycle drive behind [`parent_lifecycle_arm`] and
/// the configured-agents startup driver: adopt the [`Role::Parent`] role,
/// guard the realm registry, resolve the own artifact, then realm-spawn
/// it into a fresh realm on a plugin-owned thread, adopt the child over
/// the wire, and route the lifecycle call into the realm. The reply is
/// the child's reply (the session-handle face is unchanged).
///
/// `realm_spawn` must originate on a plugin-owned thread — the host call
/// thread is a foreign entry. The scope-spawned worker is joined inside
/// this entry; that is safe because the child's `setup`, handshake, and
/// local lifecycle arms touch only global services (session-persistence
/// and friends), never this activation's `agent` face — the exact
/// condition the realm-partner example documents (the join would
/// deadlock only against a child that requires its spawner back).
///
/// # Errors
///
/// Returns the adoption, registry guard, artifact-resolution, spawn,
/// handshake, or routed-call refusal.
fn drive_lifecycle(
    outbound: Outbound,
    shared: &Shared,
    payload: &[u8],
    arm: LifecycleArm,
    session_id: &str,
) -> Result<Vec<u8>, String> {
    adopt_role(shared, current_role(shared), Role::Parent)?;
    guard_realm_registry(shared, session_id)?;
    // The artifact search is pure filesystem probing; it needs no
    // plugin-owned thread. Resolving it here also keeps the worker
    // body testable with an arbitrary path.
    let path = own_artifact_path().ok_or_else(|| {
        "fr: cannot locate plugin artifacts (fr-agent-loop dylib not found in FR_PLUGIN_PATH, \
         the executable directory, or its parent)"
            .to_owned()
    })?;
    let payload = payload.to_vec();
    let session_id = session_id.to_owned();
    std::thread::scope(|scope| {
        scope
            .spawn(move || spawn_session_realm(outbound, shared, &payload, arm, &session_id, &path))
            .join()
            .unwrap_or_else(|_| Err("session realm spawn panicked".to_owned()))
    })
}

/// The scope-spawned worker body: spawn this artifact's own dylib into
/// a fresh realm, adopt the child, route the lifecycle call, and
/// register the session's realm on success (retiring the child on a
/// routed-call failure leaves no half-made realm).
///
/// # Errors
///
/// Returns the spawn, handshake, or routed-call refusal.
fn spawn_session_realm(
    outbound: Outbound,
    shared: &Shared,
    payload: &[u8],
    arm: LifecycleArm,
    session_id: &str,
    path: &str,
) -> Result<Vec<u8>, String> {
    let spawned = SpawnedRealm::decode(
        &outbound
            .realm_spawn(0, path, Some(REALM_CHILD_CONFIG))
            .map_err(|error| format!("session realm spawn failed: {error}"))?,
    )?;
    if let Err(error) = outbound.realm_require(
        spawned.realm,
        SERVICE_NAME,
        METHOD_REALM_ADOPT,
        REALM_ADOPT_PAYLOAD,
    ) {
        // The handshake failed: the child is unusable, dispose it before
        // the refusal surfaces (the same leave-no-residue leg as the
        // routed lifecycle below).
        let _cleanup = outbound.realm_retire(spawned.child);
        return Err(format!("session realm adopt failed: {error}"));
    }
    let method = match arm {
        LifecycleArm::Create => METHOD_CREATE,
        LifecycleArm::Resume => METHOD_RESUME,
    };
    let reply = match outbound.realm_require(spawned.realm, SERVICE_NAME, method, payload) {
        Ok(reply) => reply,
        Err(error) => {
            // A failed child leaves no residue: dispose it before the
            // refusal surfaces (the ABI's leave-no-residue semantics).
            let _cleanup = outbound.realm_retire(spawned.child);
            return Err(format!("session realm lifecycle failed: {error}"));
        }
    };
    shared
        .realms
        .lock()
        .expect("realm registry lock poisoned")
        .insert(session_id.to_owned(), (spawned.realm, spawned.child));
    Ok(reply)
}

impl LifecycleArm {
    /// The payload-decoding entry name used in refusal text.
    const fn entry(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Resume => "resume",
        }
    }
}

/// The production configured-agents startup driver (the dsh constructor
/// startup arms' fr carrier): the parent CREATE/RESUME drive over the
/// copied vtable and the shared registries, plus the persistence
/// presence probe, the registry drain wait, and the contained failure
/// report (warn plus the `agent-loop/config-start-failed` event).
struct ParentStartupDriver<'a> {
    /// The copied vtable (the startup thread's own face).
    outbound: Outbound,
    /// The activation's shared registries and startup gate.
    shared: &'a Shared,
}

impl crate::configured_agents::LifecycleDriver for ParentStartupDriver<'_> {
    fn persistence_present(&self) -> bool {
        self.outbound
            .require(
                fr_wire::services::session_persistence::SERVICE_NAME,
                fr_wire::services::session_persistence::METHOD_DESCRIBE,
                b"{}",
            )
            .is_ok()
    }

    fn create(&self, call: &ConfiguredCall) -> Result<(), String> {
        self.drive(call, LifecycleArm::Create)
    }

    fn resume(&self, call: &ConfiguredCall) -> Result<(), String> {
        self.drive(call, LifecycleArm::Resume)
    }

    fn wait_draining(&self, session_id: &str) -> bool {
        self.shared.startup.wait_until(|| {
            !self
                .shared
                .realms
                .lock()
                .expect("realm registry lock poisoned")
                .contains_key(session_id)
        })
    }

    fn report_failure(&self, report: &FailureReport) {
        // The dsh ownership.isActive() gate: normal factory teardown
        // suppresses the report.
        if self.shared.startup.is_stopped() {
            return;
        }
        eprintln!(
            "agent \"{}\": config-driven {} of \"{}\" failed: {}",
            report.config_id, report.action, report.session_id, report.error
        );
        let payload = serde_json::json!({
            "sessionId": report.session_id,
            "error": report.error,
        })
        .to_string();
        if let Err(error) = self.outbound.emit(
            fr_wire::services::events::EVENT_AGENT_LOOP_CONFIG_START_FAILED,
            payload.as_bytes(),
        ) {
            eprintln!("fr-agent-loop: config-start-failed emit failed: {error:?}");
        }
    }
}

impl ParentStartupDriver<'_> {
    /// Drives one configured call through the parent lifecycle path.
    fn drive(&self, call: &ConfiguredCall, arm: LifecycleArm) -> Result<(), String> {
        let payload = configured_payload(call, arm)?;
        drive_lifecycle(self.outbound, self.shared, &payload, arm, &call.session_id)?;
        Ok(())
    }
}

/// Encodes one configured call as the wire payload (the Q9A camelCase
/// projection; absent fields stay absent).
///
/// # Errors
///
/// Returns the encoding refusal (a serialization failure only).
fn configured_payload(call: &ConfiguredCall, arm: LifecycleArm) -> Result<Vec<u8>, String> {
    let mut body = serde_json::json!({ "sessionId": call.session_id });
    if arm == LifecycleArm::Create
        && let Some(cwd) = &call.cwd
    {
        body["cwd"] = serde_json::json!(cwd);
    }
    if let Some(provider) = &call.provider {
        body["provider"] = serde_json::json!(provider);
    }
    if let Some(model) = &call.model {
        body["model"] = serde_json::json!(model);
    }
    if let Some(effort) = &call.reasoning_effort {
        body["reasoningEffort"] = serde_json::json!(effort);
    }
    if let Some(max_tokens) = call.max_tokens {
        body["maxTokens"] = serde_json::json!(max_tokens);
    }
    serde_json::to_vec(&body).map_err(|error| format!("configured payload encode failed: {error}"))
}

/// The realm-spawn handshake face: validates the role word and adopts
/// [`Role::Child`] on a role-less activation. The parent calls this on
/// its fresh child before any session traffic; a second handshake or a
/// handshake on the parent refuses (fail-closed).
///
/// # Errors
///
/// Returns the payload or adoption refusal.
fn realm_adopt_handshake(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    validate_realm_adopt_payload(payload)?;
    adopt_role(&state.shared, current_role(&state.shared), Role::Child)?;
    Ok(serde_json::to_vec(&serde_json::json!({ "adopted": true })).unwrap_or_default())
}

/// The `call` entry's fall-through face: routes one session-scoped
/// method by role first (the 18e `fiber_realm` ruling). A [`Role::Child`]
/// activation serves the method on its local session map; any other role
/// looks the session up in the realm registry and `realm_require`s the
/// child activation inside the session's realm with the original method
/// number and payload. A session with no realm entry refuses with the
/// registry text and never mints a mailbox.
///
/// # Errors
///
/// Returns the failure text the host surfaces as `STATUS_FAILED`.
fn dispatch_routed(method: u32, payload: &[u8], state: &ShellState) -> Result<Vec<u8>, String> {
    if let Some(realm) = route_session_method(method, payload, state)? {
        return state
            .sessions
            .outbound
            .realm_require(realm, SERVICE_NAME, method, payload)
            .map_err(|error| format!("agent realm call failed: {error}"));
    }
    dispatch(method, payload, &state.sessions)
}

/// Routes one session-scoped method before the local arms run: a child
/// serves locally (`None`), any other role returns the session's realm
/// label. The session id parses with the arm's entry name so refusal
/// text matches the local face.
///
/// # Errors
///
/// Returns the payload-decode refusal, or the registry text when the
/// session has no realm entry.
fn route_session_method(
    method: u32,
    payload: &[u8],
    state: &ShellState,
) -> Result<Option<u64>, String> {
    let Some(entry) = session_method_entry(method) else {
        return Ok(None);
    };
    let request: SessionRequest = parse(payload, entry)?;
    if current_role(&state.shared) == Role::Child {
        return Ok(None);
    }
    let realm = {
        let realms = state
            .shared
            .realms
            .lock()
            .expect("realm registry lock poisoned");
        realms
            .get(&request.session_id)
            .map(|(realm, _child)| *realm)
            .ok_or_else(|| format!("agent \"{}\" is not registered", request.session_id))?
    };
    Ok(Some(realm))
}
/// The realm-local CREATE arm (the dsh `agents.create` wire face),
/// served by a [`Role::Child`] activation when the parent routes the
/// original call into the session realm: guard the local driver
/// registry, create the session through the persistence face, assemble
/// the production deps, restore-fold the driver, and spawn its thread
/// into the registry. The reply carries the session identity (the
/// spec's session-handle face).
///
/// A failure past the persistence create does not roll the session
/// back: the dsh rollback unwinds through cordis effects, and the wire
/// face has no session-dispose arm — the fail-closed shape keeps the
/// persisted log, so a restart resumes cleanly.
///
/// # Errors
///
/// Returns the registry, persistence, restore, or spawn refusal.
fn create_session_driver(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: CreateRequest = parse(payload, "create")?;
    guard_local_driver_registry(state, &request.session_id)?;
    let outbound = state.sessions.outbound;
    // The caller's meta (the subagent child's `childSessionMeta`
    // projection) travels verbatim with the resolved directory merged
    // in — dsh spreads the cwd into the meta the same way
    // (child-agent.ts `childSessionMeta`).
    let mut meta = request
        .meta
        .clone()
        .unwrap_or_else(|| serde_json::json!({}));
    if !meta.is_object() {
        return Err("create meta must be a JSON object".to_owned());
    }
    if !request.cwd.is_empty() {
        meta["cwd"] = serde_json::Value::String(request.cwd.clone());
    }
    let mut create_body = serde_json::json!({
        "id": request.session_id,
        "meta": meta,
    });
    if let Some(seed) = &request.seed {
        create_body["seed"] = serde_json::json!(seed);
    }
    if let Some(inherited) = request.inherited_event_count {
        create_body["inheritedEventCount"] = serde_json::json!(inherited);
    }
    let create_body = serde_json::to_vec(&create_body)
        .map_err(|error| format!("create payload encode failed: {error}"))?;
    let reply = outbound
        .require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_CREATE,
            &create_body,
        )
        .map_err(|error| format!("session create failed: {error}"))?;
    let created: serde_json::Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("session create reply decode failed: {error}"))?;
    let created_id = created
        .get("sessionId")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "session create reply carries no sessionId".to_owned())?;
    if created_id != request.session_id {
        return Err(format!(
            "session create reply names session \"{created_id}\", expected \"{}\"",
            request.session_id
        ));
    }
    let flush_body = serde_json::to_vec(&serde_json::json!({ "id": request.session_id }))
        .map_err(|error| format!("session flush encode failed: {error}"))?;
    outbound
        .require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_FLUSH,
            &flush_body,
        )
        .map_err(|error| format!("session create flush failed: {error}"))?;
    attach_session_driver(
        state,
        &request.session_id,
        &request.cwd,
        AgentOptions {
            provider: request.provider,
            model: request.model,
            reasoning_effort: request.reasoning_effort,
            max_tokens: validated_max_tokens(request.max_tokens)?,
        },
        "startup",
    )
}
/// The realm-local RESUME arm (the dsh `agents.resume` wire face),
/// served by a [`Role::Child`] activation: guard the local registry,
/// take the persistence write claim and crash-repair closers
/// (method 6 = the full `resumeWith` chain), read the session header
/// for the workspace path, and attach the restored driver.
///
/// # Errors
///
/// Returns the registry, persistence, header-read, restore, or spawn
/// refusal.
fn resume_session_driver(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: ResumeRequest = parse(payload, "resume")?;
    guard_local_driver_registry(state, &request.session_id)?;
    let outbound = state.sessions.outbound;
    let resume_body = serde_json::to_vec(&serde_json::json!({ "id": request.session_id }))
        .map_err(|error| format!("resume payload encode failed: {error}"))?;
    let resume_reply = outbound
        .require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_RESUME,
            &resume_body,
        )
        .map_err(|error| format!("session resume failed: {error}"))?;
    // The reply carries the recorded cwd (additive): the alternative, a
    // SESSION_READ for one field, re-serializes the whole log on every
    // resume. An absent field falls back to the header read.
    let cwd = serde_json::from_slice::<serde_json::Value>(&resume_reply)
        .ok()
        .and_then(|value| {
            value
                .get("cwd")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
        .map_or_else(
            || {
                SessionReadsClient::new(outbound, &request.session_id)
                    .session_header()
                    .map_err(|error| format!("session header read failed: {error}"))
                    .map(|header| header.cwd.unwrap_or_default())
            },
            Ok,
        )?;
    attach_session_driver(
        state,
        &request.session_id,
        &cwd,
        AgentOptions {
            provider: request.provider,
            model: request.model,
            reasoning_effort: request.reasoning_effort,
            max_tokens: validated_max_tokens(request.max_tokens)?,
        },
        "resume",
    )
}

/// Publishes the serial `agent/created` lifecycle event after the
/// session's driver is attached (the dsh `agents.announce`
/// initialization window). The dispatch runs on a plugin-owned thread:
/// the create/resume entry itself is a foreign call whose held instance
/// lock must not be re-entered by a listener requiring the agent service.
///
/// # Errors
///
/// Returns the payload encode refusal or the host dispatch failure.
fn dispatch_agent_created(
    outbound: Outbound,
    session_id: &str,
    source: &str,
) -> Result<(), String> {
    let payload = serde_json::to_vec(&serde_json::json!({
        "sessionId": session_id,
        "source": source,
    }))
    .map_err(|error| format!("agent/created payload encode failed: {error}"))?;
    let event = fr_wire::services::events::EVENT_AGENT_CREATED;
    std::thread::scope(|scope| {
        scope
            .spawn(move || outbound.dispatch(event, crate::outbound::SERIAL_MODE, &payload))
            .join()
            .map_err(|_ignored| "agent/created dispatch thread panicked".to_owned())?
            .map(|_reply| ())
            .map_err(|error| format!("{event} dispatch failed: {error}"))
    })
}
/// Builds the production driver over the created/claimed session,
/// spawns its thread, registers the handle, and publishes `agent/created`.
/// The mailbox attaches through the same helper the inbound faces use, so a
/// send queued before the attach drains into the live driver (decision 46).
/// The driver thread parks on a start gate until the `agent/created`
/// dispatch settles, so a pre-attached command cannot run a pre-step
/// before `SessionStart` listeners staged their context. A dispatch failure
/// rolls the attached session back (driver joined, write lease released)
/// instead of leaving a live driver behind a failed create/resume call.
///
/// # Errors
///
/// Returns the restore, spawn, or `agent/created` dispatch refusal.
fn attach_session_driver(
    state: &ShellState,
    session_id: &str,
    cwd: &str,
    options: AgentOptions,
    created_source: &str,
) -> Result<Vec<u8>, String> {
    let mailbox = session_mailbox(&state.sessions, session_id);
    let events = Arc::new(AgentEvents::new(
        state.sessions.outbound,
        Arc::new(|warning: &str| eprintln!("fr: agent-loop: {warning}")),
    ));
    let driver = LoopDriver::new(
        session_id,
        options,
        Arc::clone(&mailbox),
        Arc::clone(&events),
        production_deps(state.sessions.outbound, session_id, cwd),
    )
    .map_err(|error| format!("driver restore failed: {error}"))?;
    let start_gate = Arc::new(std::sync::Barrier::new(2));
    let handle = spawn_driver(session_id, driver, Some(Arc::clone(&start_gate)))?;
    state
        .drivers
        .lock()
        .expect("driver registry lock poisoned")
        .insert(session_id.to_owned(), handle);
    // The driver mount (the dsh `composeAgent` setup's `presets.mount`;
    // the 2026-11-29 preset-mode slice): every session-driver creation
    // re-applies the session's selected preset (resume included — the
    // projection survives the process restart, so the mount restores the
    // restriction face the new process's tools registry never saw).
    //
    // The mount runs detached on its own thread AFTER the driver is
    // registered: the require chain (agentPresets → session-projections
    // reads → tools writes) is synchronous cross-plugin, and doing it on
    // the attach path wedged the TUI's first frame (the attach caller
    // holds the session-realm lifecycle while the child activation's
    // vtable serializes against the preset's own activation). Detached,
    // a mount failure degrades to the plain native session with a stderr
    // diagnostic, never a driver-creation error; the executor's faces
    // are idempotent writes, so a mount racing the first turn at worst
    // delays the preset face by milliseconds.
    {
        let outbound = state.sessions.outbound;
        let session = session_id.to_owned();
        let shutdown = Arc::clone(&state.mount_shutdown);
        let spawned = std::thread::Builder::new()
            .name(format!("preset-mount-{session_id}"))
            .spawn(move || {
                // The shutdown latch: a mount arriving after teardown
                // begins skips instead of firing a require into a freeing
                // vtable (join cannot interrupt a stuck require, so the
                // latch is the post-shutdown arm).
                if shutdown.load(std::sync::atomic::Ordering::Acquire) {
                    return;
                }
                match outbound.require(
                    fr_wire::services::agent_presets::SERVICE_NAME,
                    fr_wire::services::agent_presets::METHOD_MOUNT,
                    serde_json::to_vec(&serde_json::json!({ "sessionId": session }))
                        .unwrap_or_default()
                        .as_slice(),
                ) {
                    Ok(reply) => {
                        if let Ok(parsed) = serde_json::from_slice::<serde_json::Value>(&reply) {
                            if let Some(preset) = parsed
                                .get("agentPreset")
                                .and_then(serde_json::Value::as_str)
                            {
                                eprintln!(
                                    "fr-agent-preset: session \"{session}\" mounted preset \"{preset}\""
                                );
                            }
                            // The apply-face failures ride the reply: a
                            // mount that says mounted while faces refused
                            // is a partial apply — every refused face is a
                            // visible line here, never a silent success.
                            if let Some(failures) = parsed
                                .get("failures")
                                .and_then(serde_json::Value::as_array)
                            {
                                for failure in failures {
                                    eprintln!(
                                        "fr-agent-preset: session \"{session}\" face failure: {failure}"
                                    );
                                }
                            }
                        }
                    }
                    Err(error) => {
                        let detail = String::from_utf8_lossy(&error.detail);
                        eprintln!("fr-agent-preset: session \"{session}\" mount skipped: {detail}");
                    }
                }
            });
        // The teardown discipline: the handle joins at shutdown (the
        // thread holds an Outbound vtable copy). A failed spawn is the
        // resource-exhaustion arm: the session still boots, the mount
        // face degrades and the next attach re-applies.
        if let Ok(handle) = spawned
            && let Ok(mut handles) = state.mount_handles.lock()
        {
            handles.push(handle);
        }
    }
    let dispatch = dispatch_agent_created(state.sessions.outbound, session_id, created_source);
    // Release the driver thread only after the `agent/created` dispatch
    // settled (staged SessionStart context is in place for the first
    // pre-step; a failed dispatch rolls the session back).
    let _ = start_gate.wait();
    if let Err(error) = dispatch {
        rollback_attached_session(state, session_id);
        return Err(error);
    }
    Ok(serde_json::to_vec(&serde_json::json!({
        "sessionId": session_id,
    }))
    .unwrap_or_default())
}

/// Rolls back a driver attached by create/resume after the `agent/created`
/// dispatch failed: joins the driver thread, drops the mailbox, and
/// releases the session write lease (the persisted log stays so a retry
/// can resume cleanly).
fn rollback_attached_session(state: &ShellState, session_id: &str) {
    let mailbox = state
        .sessions
        .sessions
        .lock()
        .expect("session map lock poisoned")
        .remove(session_id);
    if let Some(mailbox) = mailbox {
        mailbox.request_shutdown();
    }
    let driver = state
        .drivers
        .lock()
        .expect("driver registry lock poisoned")
        .remove(session_id);
    if let Some(driver) = driver {
        let _joined = driver.join();
    }
    if let Err(error) = dispose_session_record(state.sessions.outbound, session_id) {
        eprintln!("fr: agent-loop: create rollback dispose failed: {error}");
    }
}

/// Refuses a second local driver for one session id at a child
/// activation (the dsh registry insert guard, index.ts:469; the registry
/// check precedes all persistence I/O). The parent arm guards the realm
/// registry instead ([`guard_realm_registry`]).
///
/// # Errors
///
/// Returns the dsh verbatim replacement refusal.
fn guard_local_driver_registry(state: &ShellState, session_id: &str) -> Result<(), String> {
    if state
        .drivers
        .lock()
        .expect("driver registry lock poisoned")
        .contains_key(session_id)
    {
        return Err(format!("agent \"{session_id}\" is already registered"));
    }
    Ok(())
}

/// Refuses a second realm for one session id at the parent (the dsh
/// registry insert guard, index.ts:469; the registry check precedes all
/// spawn and persistence I/O). The realm registry is the parent's
/// liveness view; the child's local create arm keeps its own driver
/// registry guard.
///
/// # Errors
///
/// Returns the dsh verbatim replacement refusal.
fn guard_realm_registry(shared: &Shared, session_id: &str) -> Result<(), String> {
    if shared
        .realms
        .lock()
        .expect("realm registry lock poisoned")
        .contains_key(session_id)
    {
        return Err(format!("agent \"{session_id}\" is already registered"));
    }
    Ok(())
}

/// The LIVE arm (the dsh `agents.get` liveness read): reports whether a
/// session realm is registered at the parent (or a driver is attached at
/// a child). It never touches the session map, so a probe cannot mint a
/// mailbox (the spec's no-create pin).
///
/// # Errors
///
/// Returns the payload decode refusal.
fn live_probe(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: SessionRequest = parse(payload, "live")?;
    let live = session_is_live(state, &request.session_id);
    Ok(serde_json::to_vec(&serde_json::json!({ "live": live })).unwrap_or_default())
}

/// The batch liveness arm (the ACP `session/list` filter): one round trip
/// answers every candidate id with the single [`live_probe`] rule.
///
/// The request carries `sessionIds`; the reply carries `live` as an object
/// keyed by every asked id. Like the single probe it never mints a mailbox.
///
/// # Errors
///
/// Returns the payload decode refusal.
fn live_set(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: LiveSetRequest = parse(payload, "live-set")?;
    let mut live = serde_json::Map::with_capacity(request.session_ids.len());
    for id in &request.session_ids {
        live.insert(
            id.clone(),
            serde_json::Value::Bool(session_is_live(state, id)),
        );
    }
    Ok(serde_json::to_vec(&serde_json::json!({ "live": live })).unwrap_or_default())
}

/// Whether one session is live at this activation: a registered realm at
/// the parent, an attached driver at a child (the dsh `agents.get` read).
fn session_is_live(state: &ShellState, session_id: &str) -> bool {
    match current_role(&state.shared) {
        Role::Child => state
            .drivers
            .lock()
            .expect("driver registry lock poisoned")
            .contains_key(session_id),
        _ => state
            .shared
            .realms
            .lock()
            .expect("realm registry lock poisoned")
            .contains_key(session_id),
    }
}

/// Handles one `llm/chunk-ready` notification (the on-event fast path:
/// no `require`, no blocking — PRD decision 46).
///
/// Raises the session's one-bit pending wake; the generation id
/// validates the wire shape but is never consumed — the loop pulls real
/// chunks from the provider's buffer.
///
/// # Errors
///
/// Returns the failure text for a malformed notification payload.
pub fn handle_chunk_ready(payload: &[u8], sessions: &SessionMap) -> Result<(), String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Notification {
        session_id: String,
        /// Pinned for wire-shape validation only (Q84-B2: the wake is a
        /// one-bit signal; the id is never consumed).
        #[expect(
            dead_code,
            reason = "wire-shape pin: the id validates the payload but is never consumed"
        )]
        generation_id: String,
    }
    let notification: Notification = serde_json::from_slice(payload)
        .map_err(|error| format!("{EVENT_CHUNK_READY} payload is invalid: {error}"))?;
    let Notification { session_id, .. } = notification;
    session_mailbox(sessions, &session_id).notify_chunks();
    Ok(())
}

/// Handles one `tools/settled` notification (the on-event fast path: no
/// `require`, no blocking — PRD decision 46).
///
/// Fans the one-bit pending wake out to every session mailbox: the
/// payload carries only the settling call's token — no session routing
/// — so each parked driver receives the wake and re-polls its own
/// settlement queue; a driver without pending settlements absorbs it
/// with one empty poll (Q84-B2: duplication and loss are harmless for a
/// one-bit wake).
///
/// # Errors
///
/// Returns the failure text for a malformed notification payload.
pub fn handle_tools_settled(payload: &[u8], sessions: &SessionMap) -> Result<(), String> {
    #[derive(Deserialize)]
    struct Notification {
        /// Pinned for wire-shape validation only (Q84-B2: the wake is a
        /// one-bit signal; the token routes nothing).
        #[expect(
            dead_code,
            reason = "wire-shape pin: the token validates the payload but routes nothing"
        )]
        token: u64,
    }
    let _notification: Notification = serde_json::from_slice(payload)
        .map_err(|error| format!("{EVENT_TOOLS_SETTLED} payload is invalid: {error}"))?;
    sessions.notify_tool_settled();
    Ok(())
}

/// The shell's activation state.
///
/// Carries the outbound seam, the per-session mailboxes and driver
/// threads, the adopted role, and — at the parent — the session realm
/// registry. Fields stay private; the shell's arms and the test surface
/// go through the constructors and helpers.
#[derive(Debug)]
pub struct ShellState {
    /// The activation-scoped registry: the copied vtable (retained as the
    /// [`Outbound`] seam) and the per-session mailboxes.
    sessions: SessionMap,
    /// Loop-thread handles by session id; `teardown` joins every entry
    /// before the state (and with it the vtable) is released. A parent
    /// activation never spawns loop threads — its children hold their
    /// own registries — so this map stays empty at the parent.
    drivers: Mutex<HashMap<String, std::thread::JoinHandle<()>>>,
    /// The registry pair shared with the configured-agents startup
    /// thread: the `Arc` keeps the sharing free of `&mut ShellState`
    /// aliasing (call entries hold `&mut ShellState`, the startup thread
    /// holds `Arc` clones of the same mutexes).
    shared: Arc<Shared>,
    /// The configured-agents startup thread; `teardown` stops the gate
    /// and joins it before the state (and with it the vtable) is
    /// released (the v3 UB discipline).
    startup_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    /// The preset-mount threads' handles (the teardown discipline: every
    /// plugin-owned thread joins before `teardown` returns — the mount
    /// thread holds an Outbound vtable copy, so a require firing after
    /// teardown is the documented UB window this registry closes).
    mount_handles: Mutex<Vec<std::thread::JoinHandle<()>>>,
    /// The shutdown latch the mount threads watch (join needs the thread
    /// to finish; a stuck require cannot be interrupted, so the latch
    /// only marks a post-shutdown mount as skipped).
    mount_shutdown: Arc<std::sync::atomic::AtomicBool>,
}

/// The registry pair behind [`ShellState::shared`].
#[derive(Debug)]
struct Shared {
    /// The activation role (the 18e `fiber_realm` ruling): `Undefined`
    /// until the first role-defining call adopts `Parent` (CREATE/RESUME)
    /// or `Child` (the realm-spawn handshake).
    role: Mutex<Role>,
    /// The parent-side registry of spawned session realms: session id to
    /// the (realm label, child handle) pair. The realm label routes the
    /// session methods; the child handle settles the failure cleanup.
    realms: Mutex<HashMap<String, (u64, u64)>>,
    /// The configured-startup gate (stop flag + drain-wait condvar).
    startup: crate::configured_agents::StartupGate,
}

impl ShellState {
    /// Assembles one fresh, role-less activation over the copied vtable.
    fn new(outbound: Outbound) -> Self {
        Self {
            sessions: SessionMap::new(outbound),
            drivers: Mutex::new(HashMap::new()),
            shared: Arc::new(Shared {
                role: Mutex::new(Role::Undefined),
                realms: Mutex::new(HashMap::new()),
                startup: crate::configured_agents::StartupGate::default(),
            }),
            startup_thread: Mutex::new(None),
            mount_handles: Mutex::new(Vec::new()),
            mount_shutdown: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }
}

/// Broadcasts shutdown to every session mailbox, then joins every loop
/// thread. The broadcast happens before the joins so a parked driver
/// observes the flag and exits instead of keeping the join waiting; a
/// driver that panicked is already loud, so its join result is dropped
/// rather than re-panicking through teardown.
///
/// # Panics
///
/// Panics if either lock is poisoned (a holder panicked).
fn shutdown_and_join(
    map: &SessionMap,
    drivers: &Mutex<HashMap<String, std::thread::JoinHandle<()>>>,
) {
    let mailboxes: Vec<Arc<SessionMailbox>> = map
        .sessions
        .lock()
        .expect("session map lock poisoned")
        .values()
        .cloned()
        .collect();
    for mailbox in &mailboxes {
        mailbox.request_shutdown();
    }
    let drained: Vec<(String, std::thread::JoinHandle<()>)> = drivers
        .lock()
        .expect("driver registry lock poisoned")
        .drain()
        .collect();
    let mut session_ids: Vec<String> = Vec::with_capacity(drained.len());
    for (session_id, driver) in drained {
        let _joined = driver.join();
        session_ids.push(session_id);
    }
    // Teardown runs the same disposal tail per session as the dispose arm:
    // the drivers are joined, so the store entries can retire and their
    // write leases release. A failure has no live consumer left; the
    // plugin's own warn face is the only sink.
    for session_id in &session_ids {
        if let Err(error) = dispose_session_record(map.outbound, session_id) {
            eprintln!("fr: agent-loop: teardown: {error}");
        }
    }
}

/// Runs the session-log disposal tail for one session (the dsh
/// `detachSession` step of the agent disposal sequence).
///
/// The dsh agent loop yields its `detachSession` disposer inside the
/// session scope, so the store entry and its write lease outlive the loop
/// only as long as the scope does. fr has no scope-owned disposer across
/// the plugin boundary: `session-persistence` keeps each session's detach
/// capability itself and exposes it as the dispose method, which this
/// helper drives after the driver has joined (a live driver would append
/// into a removed entry).
///
/// A failure is returned rather than swallowed: the disposal sequence's
/// other legs already aggregate their failures into the caller's reply
/// text, and a session left announced keeps its write lease, which is
/// exactly the `AlreadyOwned` refusal a later resume hits.
fn dispose_session_record(outbound: Outbound, session_id: &str) -> Result<(), String> {
    let body = serde_json::to_vec(&serde_json::json!({ "id": session_id }))
        .map_err(|error| format!("session dispose payload encode failed: {error}"))?;
    outbound
        .require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_DISPOSE,
            &body,
        )
        .map(|_reply| ())
        .map_err(|error| format!("session dispose failed: {error}"))
}

/// The child-role dispose: join one local session's driver after its
/// mailbox asks for shutdown (the M3 ACP `session/close` inside the
/// session realm), then run the session-log disposal tail.
fn dispose_local_session(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: SessionRequest = parse(payload, "dispose")?;
    let mailbox = state
        .sessions
        .sessions
        .lock()
        .expect("session map lock poisoned")
        .remove(&request.session_id);
    let Some(mailbox) = mailbox else {
        return Err(format!(
            "agent \"{}\" is not registered",
            request.session_id
        ));
    };
    mailbox.request_shutdown();
    let driver = state
        .drivers
        .lock()
        .expect("driver registry lock poisoned")
        .remove(&request.session_id);
    if let Some(driver) = driver {
        driver
            .join()
            .map_err(|_join_error| "session driver join panicked".to_owned())?;
    }
    // The driver is joined, so no append can race the store removal.
    dispose_session_record(state.sessions.outbound, &request.session_id)?;
    Ok(serde_json::to_vec(&serde_json::json!({})).unwrap_or_default())
}

/// The parent-role dispose: retire the session realm on a plugin-owned
/// thread (the ABI v6 thread discipline); the realm teardown joins the
/// child driver.
fn parent_dispose_arm(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: SessionRequest = parse(payload, "dispose")?;
    let entry = state
        .shared
        .realms
        .lock()
        .expect("realm registry lock poisoned")
        .remove(&request.session_id);
    let Some((_realm, child)) = entry else {
        return Err(format!(
            "agent \"{}\" is not registered",
            request.session_id
        ));
    };
    // The removal is the drain-wait release edge (the dsh
    // `agent/disposed`+`session/disposed` pair fires downstream of it).
    state.shared.startup.notify_release();
    let outbound = state.sessions.outbound;
    let retired =
        std::thread::scope(|scope| scope.spawn(move || outbound.realm_retire(child)).join());
    match retired {
        Ok(Ok(())) => {
            // The realm teardown joined the child driver, so the session log
            // is quiet and the disposal tail can retire the store entry
            // (without it the write lease survives and a resume refuses).
            dispose_session_record(state.sessions.outbound, &request.session_id)?;
            Ok(serde_json::to_vec(&serde_json::json!({})).unwrap_or_default())
        }
        Ok(Err(error)) => Err(format!("session realm dispose failed: {error}")),
        Err(_) => Err("session realm dispose panicked".to_owned()),
    }
}

unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host guarantees a `cap`-sized out-buffer and a writable
    // `len` slot (export-table contract).
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(DESCRIPTOR, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// The schema-valid config marker a realm-spawned child activation carries.
///
/// The root activation registers the process-global projection folds and
/// declares the durable event vocabulary in its `setup` (the contract's
/// activation-time registration). A dynamically spawned session-realm child
/// must NOT repeat those cross-plugin requires during its `setup`: its
/// parent's lane is parked inside `realm_spawn` holding the parent `agent`
/// activation lock, while `session-projections` may be parked in a fold
/// callback toward a lane that waits on that lock. The marker rides the
/// child's config through `realm_spawn` without widening the plugin config
/// schema: `configured-agent-identities` is already a host-owned field, and
/// an empty `agents` table makes its single sentinel entry inert.
const REALM_CHILD_MARKER: &str = "__fr-agent-loop-realm-child__";

/// The config bytes a session-realm child activation receives.
const REALM_CHILD_CONFIG: &[u8] = br#"{"configured-agent-identities":{"__fr-agent-loop-realm-child__":{"id":"__fr-agent-loop-realm-child__","resume":false}}}"#;

/// Whether one activation's config marks it as a realm-spawned child.
fn is_realm_child_config(config: &serde_json::Value) -> bool {
    config
        .get("configured-agent-identities")
        .and_then(serde_json::Value::as_object)
        .and_then(|identities| identities.get(REALM_CHILD_MARKER))
        .and_then(serde_json::Value::as_object)
        .is_some_and(|entry| {
            entry.len() == 2
                && entry.get("id").and_then(serde_json::Value::as_str) == Some(REALM_CHILD_MARKER)
                && entry.get("resume").and_then(serde_json::Value::as_bool) == Some(false)
        })
}

// ABI v3 hands the outbound `HostExports` vtable here. Unlike the
// fr-session and provider shells, this plugin consumes outbound calls, so
// the vtable is copied by value and retained for the activation's
// lifetime; every thread holding a copy (or an `Outbound` built from it)
// is joined before `teardown` returns (v3 thread discipline).
unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::os::raw::c_void {
    let mut startup_agents: Vec<crate::configured_agents::ConfiguredAgent> = Vec::new();
    let mut realm_child = false;
    if !host.is_null() {
        let config_bytes: &[u8] = if config.is_null() {
            b"null"
        } else {
            // SAFETY: the activation contract keeps `config` readable
            // for this call; absent config arrives as null.
            unsafe { std::slice::from_raw_parts(config, config_len) }
        };
        let Ok(config_value) = serde_json::from_slice::<serde_json::Value>(config_bytes) else {
            return std::ptr::null_mut();
        };
        if fr_schema::validate_plugin_config("fr-agent-loop", &config_value).is_err() {
            return std::ptr::null_mut();
        }
        realm_child = is_realm_child_config(&config_value);
        // The configured-agents startup table (dsh agent-loop
        // index.ts:365-372: launcher identities applied, then the
        // identity constraints validated — all before any registration
        // below, so a rejected constructor leaves nothing behind).
        let Ok(table) = crate::configured_agents::parse(&config_value) else {
            return std::ptr::null_mut();
        };
        startup_agents = match table.launcher_identities {
            Some(identities) => {
                crate::configured_agents::apply_launcher_identities(table.agents, &identities)
            }
            None => table.agents,
        };
        if let Err(error) = crate::configured_agents::validate(&startup_agents) {
            eprintln!("fr-agent-loop: {error}");
            return std::ptr::null_mut();
        }
    }
    if host.is_null() {
        // Without the vtable the loop threads cannot reach any consumed
        // service: fail the activation loudly instead of half-alive.
        return std::ptr::null_mut();
    }
    // SAFETY: the host exports pointer is valid for the duration of
    // `setup`; the vtable is copied by value (v3 contract).
    let host = unsafe { *host };
    let outbound = Outbound::new(host);
    // The D31 grants that close the skills declaration cycle: this
    // activation now declares `skills` (provided by fr-tools-builtin), so
    // the two consumers that used to declare `agent` in reverse —
    // fr-tools-builtin (completion notices) and fr-working-directory
    // (agent inject) — receive the capability through this grant instead.
    // The targets are committed by the inject chain (skills →
    // tools-builtin → working-directory), so the timing holds.
    for target in ["builtin-tools", "working-directory", "approval"] {
        if let Err(error) = outbound.grant(target, fr_wire::services::agent::SERVICE_NAME) {
            eprintln!("fr-agent-loop: grant {target} <- agent failed: {error:?}");
            return std::ptr::null_mut();
        }
    }
    // The projection registrations (the 2026-11-12 assembly-gap fix; dsh
    // agent-loop/index.ts:378-380 registers the same pair at activation).
    // The relay cold-folds through this activation's fold endpoints, so
    // the fold-call grant rides the committed inject — session-projections
    // resolves before setup runs (the presets grant is the precedent).
    if let Err(error) = outbound.grant(
        fr_wire::services::session_projections::SERVICE_NAME,
        fr_wire::services::agent::SERVICE_NAME,
    ) {
        eprintln!("fr-agent-loop: grant session-projections <- agent failed: {error:?}");
        return std::ptr::null_mut();
    }
    if !realm_child {
        for registration in crate::fold_endpoint::registrations(
            METHOD_FOLD,
            METHOD_FOLD_INBOX,
            crate::model_selection::METHOD_FOLD_MODEL_SELECTION,
        ) {
            let Ok(bytes) = serde_json::to_vec(&registration) else {
                return std::ptr::null_mut();
            };
            if let Err(error) = outbound.require(
                fr_wire::services::session_projections::SERVICE_NAME,
                fr_wire::services::session_projections::METHOD_REGISTER,
                &bytes,
            ) {
                eprintln!("fr-agent-loop: projection register failed: {error:?}");
                return std::ptr::null_mut();
            }
        }
        // Declare the loop's durable extension events to the process-wide
        // vocabulary aggregate. Parent and realm children share one global
        // session service, so only the root activation needs this
        // idempotent ensure; a child skips the cross-plugin require (see
        // REALM_CHILD_CONFIG).
        let declare = serde_json::json!({
            "types": ["agent/inbox/spliced", fr_wire::event::event_type::MODEL_SELECTION],
        });
        if let Ok(bytes) = serde_json::to_vec(&declare)
            && let Err(_error) = outbound.require(
                fr_wire::services::session_persistence::SERVICE_NAME,
                fr_wire::services::session_persistence::METHOD_DECLARE_EVENT_TYPES_ENSURE,
                &bytes,
            )
        {
            return std::ptr::null_mut();
        }
    }
    let state = Box::new(ShellState::new(outbound));
    if !startup_agents.is_empty() {
        // The configured-agents startup thread (the 36e Q2a ruling; dsh
        // runs the same arms as constructor-tracked startup tasks). The
        // child activations receive no config (the kernel activates
        // realm children with `None`), so only the root activation ever
        // spawns this thread.
        let shared = Arc::clone(&state.shared);
        let handle = std::thread::spawn(move || {
            let driver = ParentStartupDriver {
                outbound,
                shared: &shared,
            };
            crate::configured_agents::run_startup(&startup_agents, &driver);
        });
        *state
            .startup_thread
            .lock()
            .expect("startup thread lock poisoned") = Some(handle);
    }
    Box::into_raw(state).cast::<std::os::raw::c_void>()
}

unsafe extern "C" fn call(
    handle: *mut std::os::raw::c_void,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: the host passes back a handle previously returned by `setup`
    // and not yet released via `teardown`.
    let state = unsafe { &mut *(handle.cast::<ShellState>()) };
    // The host contract delivers `in_data` valid for `in_len` readable
    // bytes; an empty payload arrives as null/0 and never dereferences the
    // pointer, which `from_raw_parts` requires non-null even for a
    // zero-length slice.
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid
        // for `in_len` readable bytes per the host contract.
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
    };
    let reply = match dispatch_lifecycle(method, payload, state)
        .unwrap_or_else(|| dispatch_routed(method, payload, state))
    {
        Ok(reply) => reply,
        Err(message) => {
            let body = serde_json::json!({ "error": message }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            return STATUS_FAILED;
        }
    };
    // SAFETY: host buffer contract.
    if unsafe { write_out(&reply, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

// The two listened events (`llm/chunk-ready`, `tools/settled` — both
// emit dispatch): raise the one-bit wake and return. No `require`, no
// blocking — the on-event fast-path invariant.
unsafe extern "C" fn on_event(
    handle: *mut std::os::raw::c_void,
    event: u32,
    _mode: u32,
    in_data: *const u8,
    in_len: usize,
    _next_available: u32,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: live handle per the export-table contract.
    let state = unsafe { &mut *(handle.cast::<ShellState>()) };
    // Same empty-payload shape as `call` (null/0 pairs).
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid
        // for `in_len` readable bytes per the host contract.
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
    };
    let handled = match event {
        EV_CHUNK_READY => handle_chunk_ready(payload, &state.sessions),
        EV_TOOLS_SETTLED => handle_tools_settled(payload, &state.sessions),
        _ => return STATUS_FAILED,
    };
    match handled {
        Ok(()) => {
            // SAFETY: host buffer contract; an empty JSON object reply.
            if unsafe { write_out(b"{}", out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(message) => {
            let body = serde_json::json!({ "error": message }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            STATUS_FAILED
        }
    }
}

// No waterfall listeners are declared, so the host never defers into
// `on_next`.
const unsafe extern "C" fn on_next(
    _handle: *mut std::os::raw::c_void,
    _event: u32,
    _chain_status: i32,
    _data: *const u8,
    _len: usize,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_FAILED
}

unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    // The startup gate stops first (late failure reports are suppressed,
    // drain waiters wake), then the startup thread joins before the state
    // (and with it the vtable) is released (the v3 UB discipline).
    state.shared.startup.stop();
    let startup = state
        .startup_thread
        .lock()
        .expect("startup thread lock poisoned")
        .take();
    if let Some(handle) = startup {
        let _joined = handle.join();
    }
    shutdown_and_join(&state.sessions, &state.drivers);
    // The preset-mount threads join here (the vtable UB discipline): the
    // latch flips first so a mount still racing the attach window skips
    // instead of requiring into the freeing activation, then the handles
    // join bounded by their own require completion.
    state
        .mount_shutdown
        .store(true, std::sync::atomic::Ordering::Release);
    if let Ok(mut handles) = state.mount_handles.lock() {
        for handle in handles.drain(..) {
            let _joined = handle.join();
        }
    }
}

mod export;

#[cfg(test)]
mod tests {
    use super::{
        CancelCause, InboundCommand, LifecycleArm, METHOD_CANCEL, METHOD_CREATE, METHOD_DESCRIBE,
        METHOD_DISPOSE, METHOD_FOLLOWUP, METHOD_INBOX_MUTATE, METHOD_INJECT, METHOD_LIVE,
        METHOD_LIVE_SET, METHOD_MAINTENANCE_BEGIN, METHOD_MAINTENANCE_END, METHOD_MAINTENANCE_POLL,
        METHOD_REALM_ADOPT, METHOD_RESUME, METHOD_SEND, METHOD_SET_OPTIONS, METHOD_STATUS,
        METHOD_STEER, PLUGIN_NAME, SessionMap, ShellState, dispatch, dispatch_lifecycle,
        dispatch_routed, handle_chunk_ready, handle_tools_settled, parent_lifecycle_arm,
        realm_adopt_handshake, session_mailbox, shutdown_and_join,
    };
    use crate::driver::AgentOptions;
    use crate::inbox::InboxTarget;
    use crate::outbound::Outbound;
    use crate::realm_parent::Role;
    use dougong_abi::{HostExports, STATUS_FAILED, STATUS_OK, write_out};
    use fr_wire::message::Message;
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::sync::{Arc, Mutex};

    // Quiet test doubles so tests can build a vtable without a host.
    unsafe extern "C" fn quiet_require(
        _host: *mut c_void,
        _service: *const u8,
        _service_len: usize,
        _method: u32,
        _in_data: *const u8,
        _in_len: usize,
        _out_buf: *mut u8,
        _cap: usize,
        _out_len: *mut usize,
    ) -> i32 {
        STATUS_OK
    }

    unsafe extern "C" fn quiet_emit(
        _host: *mut c_void,
        _event: *const u8,
        _event_len: usize,
        _payload: *const u8,
        _payload_len: usize,
    ) -> i32 {
        STATUS_OK
    }

    /// One quiet outbound seam for shell-state constructions that never
    /// make outbound calls.
    fn quiet_outbound() -> Outbound {
        Outbound::new(HostExports {
            grant: crate::outbound::quiet_grant,
            dispatch: crate::outbound::noop_dispatch,
            host_handle: std::ptr::null_mut(),
            require: quiet_require,
            emit: quiet_emit,
            realm_spawn: fr_wire::vtable::realm_stubs::spawn,
            realm_retire: fr_wire::vtable::realm_stubs::retire,
            realm_require: fr_wire::vtable::realm_stubs::require,
            ..fr_wire::vtable::inert_host_exports()
        })
    }

    fn empty_map() -> SessionMap {
        SessionMap::new(quiet_outbound())
    }

    /// A non-waking injection (dsh `inject`) must still wake a driver that
    /// is already parked, or the queued command is never consumed: the
    /// status query keeps folding it into `Running`, so the headless
    /// completion fence never resolves and the run hangs to its timeout.
    /// The wake must not open a turn — `apply_commands` splices the inbox
    /// and the loop parks again, which is the dsh "never initiates driver
    /// activity" contract.
    #[test]
    fn a_non_waking_injection_wakes_a_parked_driver() {
        use std::sync::Arc;
        use std::sync::mpsc;
        use std::time::Duration;

        let map = empty_map();
        let mailbox = session_mailbox(&map, "s1");
        let (entered_tx, entered_rx) = mpsc::channel::<()>();
        let (woke_tx, woke_rx) = mpsc::channel::<()>();
        let waiter = Arc::clone(&mailbox);
        let handle = std::thread::spawn(move || {
            entered_tx.send(()).expect("entered");
            waiter.wait_idle();
            woke_tx.send(()).expect("woke");
        });

        // The waiter latches "about to park"; a short sleep lets it reach
        // the condvar. Without the sleep the enqueue could land first and
        // the predicate would return without ever parking — an arm the
        // test must not accept as proof of the wake.
        entered_rx.recv().expect("waiter started");
        std::thread::sleep(Duration::from_millis(100));
        assert!(
            woke_rx.try_recv().is_err(),
            "the waiter must still be parked before the enqueue"
        );

        mailbox.enqueue(InboundCommand::Input {
            target: InboxTarget::NextStep,
            message: user_message("injected"),
            wakeup: false,
        });
        woke_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("a non-waking injection wakes the parked driver");
        handle.join().expect("waiter joins");

        let drained = mailbox.drain_commands();
        assert_eq!(drained.len(), 1, "the command is queued for the driver");
        assert!(matches!(
            &drained[0],
            InboundCommand::Input { wakeup: false, .. }
        ));
    }

    fn user_message(text: &str) -> Message {
        serde_json::from_value(serde_json::json!({
            "role": "user",
            "id": format!("msg-{text}"),
            "content": [{ "type": "text", "text": text }],
            "source": { "kind": "user" },
        }))
        .expect("fixture message")
    }

    fn input_payload(message_text: &str) -> serde_json::Value {
        serde_json::json!({
            "sessionId": "s1",
            "message": {
                "role": "user",
                "id": format!("msg-{message_text}"),
                "content": [{ "type": "text", "text": message_text }],
                "source": { "kind": "user" },
            },
        })
    }

    // --- The projection registrations (the 2026-11-12 assembly-gap
    // fix): a recording vtable drives the real `setup` and pins the two
    // REGISTER payloads plus the fold-call grant.

    /// One recording host: grants and requires land here; every require
    /// answers the empty-object JSON reply.
    struct SetupRecording {
        grants: Mutex<Vec<(String, String)>>,
        requires: Mutex<Vec<(String, u32, Vec<u8>)>>,
    }

    impl SetupRecording {
        fn new() -> Self {
            Self {
                grants: Mutex::new(Vec::new()),
                requires: Mutex::new(Vec::new()),
            }
        }
    }

    unsafe extern "C" fn recording_require(
        host: *mut c_void,
        service: *const u8,
        service_len: usize,
        method: u32,
        in_data: *const u8,
        in_len: usize,
        out_buf: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the handle aliases the test-owned fake.
        let recording = unsafe { &*(host.cast::<SetupRecording>()) };
        // SAFETY: both slices are readable for their lengths per the
        // vtable contract.
        let service =
            unsafe { std::str::from_utf8(std::slice::from_raw_parts(service, service_len)) }
                .unwrap_or_default()
                .to_owned();
        // SAFETY: the payload slice is readable for `in_len` bytes per
        // the vtable contract.
        let payload = unsafe { std::slice::from_raw_parts(in_data, in_len) }.to_vec();
        recording
            .requires
            .lock()
            .expect("requires lock")
            .push((service, method, payload));
        let reply = b"{}";
        // SAFETY: the reply follows the caller-owned buffer protocol.
        // The recording fake answers best-effort: a capacity loss only
        // degrades a reply the setup arms never decode.
        let _ = unsafe { dougong_abi::write_out(reply, out_buf, cap, out_len) };
        STATUS_OK
    }

    unsafe extern "C" fn recording_grant(
        host: *mut c_void,
        target: *const u8,
        target_len: usize,
        granted: *const u8,
        granted_len: usize,
    ) -> i32 {
        // SAFETY: the handle aliases the test-owned fake.
        let recording = unsafe { &*(host.cast::<SetupRecording>()) };
        // SAFETY: the target name slice is readable for `target_len`
        // bytes per the vtable contract.
        let target = unsafe { std::str::from_utf8(std::slice::from_raw_parts(target, target_len)) }
            .unwrap_or_default()
            .to_owned();
        // SAFETY: the granted name slice is readable for `granted_len`
        // bytes per the vtable contract.
        let granted =
            unsafe { std::str::from_utf8(std::slice::from_raw_parts(granted, granted_len)) }
                .unwrap_or_default()
                .to_owned();
        recording
            .grants
            .lock()
            .expect("grants lock")
            .push((target, granted));
        STATUS_OK
    }

    #[test]
    fn setup_registers_turn_boundary_and_inbox_with_fold_grant() {
        use dougong_abi::HostExports;
        let recording = Box::leak(Box::new(SetupRecording::new()));
        let host = HostExports {
            host_handle: std::ptr::from_ref(recording).cast_mut().cast::<c_void>(),
            require: recording_require,
            emit: quiet_emit,
            grant: recording_grant,
            dispatch: crate::outbound::noop_dispatch,
            realm_spawn: fr_wire::vtable::realm_stubs::spawn,
            realm_retire: fr_wire::vtable::realm_stubs::retire,
            realm_require: fr_wire::vtable::realm_stubs::require,
            ..fr_wire::vtable::inert_host_exports()
        };
        let config = b"{}";
        // SAFETY: `setup` is the ABI entry the loader calls once per
        // activation; the vtable and config bytes stay alive for the
        // call, and the returned handle is reconstructed below.
        let handle =
            unsafe { super::setup(std::ptr::from_ref(&host), config.as_ptr(), config.len()) };
        assert!(
            !handle.is_null(),
            "setup declines: the fake host refused a leg"
        );
        // SAFETY: the handle is the Box pointer `setup` leaked; the
        // reconstruction mirrors `Box::into_raw`.
        drop(unsafe { Box::from_raw(handle.cast::<super::ShellState>()) });

        let grants = recording.grants.lock().expect("grants lock").clone();
        assert!(
            grants.contains(&(
                fr_wire::services::session_projections::SERVICE_NAME.to_owned(),
                "agent".to_owned()
            )),
            "the fold-call grant is missing: {grants:?}"
        );

        let requires = recording.requires.lock().expect("requires lock").clone();
        let registers: Vec<_> = requires
            .iter()
            .filter(|(service, method, _)| {
                service == fr_wire::services::session_projections::SERVICE_NAME
                    && *method == fr_wire::services::session_projections::METHOD_REGISTER
            })
            .collect();
        assert_eq!(
            registers.len(),
            3,
            "exactly three projection registrations (turnBoundary, inbox, modelSelection)"
        );
        let rows: Vec<serde_json::Value> = registers
            .iter()
            .map(|(_, _, payload)| serde_json::from_slice(payload).expect("register payload json"))
            .collect();
        assert_eq!(rows[0]["key"], "turnBoundary");
        assert_eq!(rows[0]["stateVersion"], 2);
        assert_eq!(
            rows[0]["fold"],
            serde_json::json!({"service": "agent", "method": super::METHOD_FOLD})
        );
        assert_eq!(rows[1]["key"], "inbox");
        assert_eq!(rows[1]["stateVersion"], 1);
        assert_eq!(
            rows[1]["fold"],
            serde_json::json!({"service": "agent", "method": super::METHOD_FOLD_INBOX})
        );
        assert_eq!(rows[2]["key"], "modelSelection");
        assert_eq!(
            rows[2]["fold"],
            serde_json::json!({
                "service": "agent",
                "method": crate::model_selection::METHOD_FOLD_MODEL_SELECTION,
            })
        );
        assert_eq!(
            rows[2]["view"],
            serde_json::json!({
                "service": "agent",
                "method": crate::model_selection::METHOD_VIEW_MODEL_SELECTION,
            })
        );
    }

    #[test]
    fn realm_child_setup_skips_cross_plugin_requires() {
        use dougong_abi::HostExports;
        let recording = Box::leak(Box::new(SetupRecording::new()));
        let host = HostExports {
            host_handle: std::ptr::from_ref(recording).cast_mut().cast::<c_void>(),
            require: recording_require,
            emit: quiet_emit,
            grant: recording_grant,
            dispatch: crate::outbound::noop_dispatch,
            realm_spawn: fr_wire::vtable::realm_stubs::spawn,
            realm_retire: fr_wire::vtable::realm_stubs::retire,
            realm_require: fr_wire::vtable::realm_stubs::require,
            ..fr_wire::vtable::inert_host_exports()
        };
        let config = super::REALM_CHILD_CONFIG;
        // SAFETY: same setup contract as the root setup test; the child
        // marker is the exact config bytes the parent's realm_spawn carries.
        let handle =
            unsafe { super::setup(std::ptr::from_ref(&host), config.as_ptr(), config.len()) };
        assert!(!handle.is_null(), "the realm child setup succeeds");
        // SAFETY: the handle is the Box pointer `setup` leaked.
        drop(unsafe { Box::from_raw(handle.cast::<super::ShellState>()) });
        let requires = recording.requires.lock().expect("requires lock").clone();
        assert!(
            requires.is_empty(),
            "a realm child setup must not park on cross-plugin requires: {requires:?}"
        );
    }

    #[test]
    fn descriptor_declares_the_loop_surface() {
        let parsed: serde_json::Value = serde_json::from_slice(super::DESCRIPTOR).expect("json");
        assert_eq!(parsed["name"], PLUGIN_NAME);
        assert_eq!(parsed["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(parsed["provide"], serde_json::json!(["agent"]));
        assert_eq!(
            parsed["inject"],
            serde_json::json!([
                "llm",
                "tools",
                "system-prompt",
                "session-persistence",
                "session-projections",
                "skills",
                // The driver mount's edge (the 2026-11-29 preset-mode
                // slice; the projection-first resolution degrades to the
                // plain native session when the registry row is absent).
                "agentPresets"
            ])
        );
        assert_eq!(
            parsed["listen"],
            serde_json::json!({ "llm/chunk-ready": 1, "tools/settled": 2 })
        );
    }

    #[test]
    fn four_entries_queue_inputs_with_their_targets() {
        let map = empty_map();

        let mut send = input_payload("task");
        send["target"] = serde_json::json!("next-step");
        send["wakeup"] = serde_json::json!(true);
        dispatch(METHOD_SEND, send.to_string().as_bytes(), &map).expect("send");

        let steer = input_payload("steer");
        dispatch(METHOD_STEER, steer.to_string().as_bytes(), &map).expect("steer");

        let inject = input_payload("inject");
        dispatch(METHOD_INJECT, inject.to_string().as_bytes(), &map).expect("inject");

        let followup = input_payload("followup");
        dispatch(METHOD_FOLLOWUP, followup.to_string().as_bytes(), &map).expect("followup");

        assert_eq!(
            session_mailbox(&map, "s1").drain_commands(),
            vec![
                InboundCommand::Input {
                    target: InboxTarget::NextStep,
                    message: user_message("task"),
                    wakeup: true,
                },
                InboundCommand::Input {
                    target: InboxTarget::NextStep,
                    message: user_message("steer"),
                    wakeup: true,
                },
                InboundCommand::Input {
                    target: InboxTarget::NextStep,
                    message: user_message("inject"),
                    wakeup: false,
                },
                InboundCommand::Input {
                    target: InboxTarget::NextTurn,
                    message: user_message("followup"),
                    wakeup: true,
                },
            ]
        );
    }

    #[test]
    fn cancel_queues_the_durable_cause() {
        let map = empty_map();
        let payload = serde_json::json!({
            "sessionId": "s1",
            "cause": { "kind": "hook", "reason": "policy veto" },
            "keepInbox": true,
        });
        dispatch(METHOD_CANCEL, payload.to_string().as_bytes(), &map).expect("cancel");
        assert_eq!(
            session_mailbox(&map, "s1").drain_commands(),
            vec![InboundCommand::Cancel {
                cause: CancelCause::Hook {
                    reason: "policy veto".to_owned(),
                },
                keep_inbox: true,
            }]
        );
    }

    #[test]
    fn describe_and_unknown_methods() {
        let map = empty_map();
        let reply = dispatch(METHOD_DESCRIBE, b"{}", &map).expect("describe");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(reply["name"], PLUGIN_NAME);
        assert_eq!(reply["service"], "agent");
        let descriptor: serde_json::Value =
            serde_json::from_slice(super::DESCRIPTOR).expect("json");
        assert_eq!(reply["injects"], descriptor["inject"]);
        assert_eq!(reply["abiVersion"], dougong_abi::ABI_VERSION);

        assert!(
            dispatch(999, b"{}", &map)
                .expect_err("unknown method")
                .contains("unknown agent method 999")
        );
        let broken = input_payload("x");
        drop(broken);
        assert!(
            dispatch(METHOD_SEND, b"not json", &map)
                .expect_err("bad json")
                .contains("send payload is invalid")
        );
    }

    #[test]
    fn inbox_mutate_answers_found_false_without_enqueueing_when_the_id_is_gone() {
        // The shell consults the folded `inbox` projection first; the quiet
        // outbound answers an empty document (no state), so the id is not
        // pending and the mutate answers `found:false` without a command.
        let map = empty_map();
        let payload = serde_json::json!({
            "sessionId": "s1",
            "itemId": "msg-gone",
            "action": { "kind": "remove" },
        });
        let reply = dispatch(METHOD_INBOX_MUTATE, payload.to_string().as_bytes(), &map)
            .expect("inbox-mutate");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(
            reply,
            serde_json::json!({ "accepted": false, "found": false })
        );
        assert!(
            session_mailbox(&map, "s1").drain_commands().is_empty(),
            "a stale id never enqueues a splice"
        );
    }

    #[test]
    fn status_query_reads_the_shared_snapshot() {
        let map = empty_map();
        let payload = serde_json::json!({ "sessionId": "s1" });
        let reply = dispatch(METHOD_STATUS, payload.to_string().as_bytes(), &map).expect("status");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(reply, serde_json::json!({ "status": "idle" }));
        // A fresh session answers without materializing a driver: the cell
        // is seeded by the mailbox itself.
        let fresh = serde_json::json!({ "sessionId": "never-seen" });
        let reply = dispatch(METHOD_STATUS, fresh.to_string().as_bytes(), &map).expect("status");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(reply, serde_json::json!({ "status": "idle" }));
        assert!(
            dispatch(METHOD_STATUS, b"not json", &map)
                .expect_err("bad json")
                .contains("status payload is invalid")
        );
    }

    #[test]
    fn chunk_ready_wakes_the_session_and_coalesces_duplicates() {
        let map = empty_map();
        for generation in ["g1", "g1", "g2"] {
            let payload = serde_json::json!({
                "sessionId": "s7",
                "generationId": generation,
            });
            handle_chunk_ready(payload.to_string().as_bytes(), &map).expect("notification");
        }
        let other = serde_json::json!({ "sessionId": "s8", "generationId": "g9" });
        handle_chunk_ready(other.to_string().as_bytes(), &map).expect("other session");

        // The one-bit wake: repeated notifications coalesce into one
        // pending bit, consumed one-shot (Q84-B2 — a signal, not a fact
        // cache).
        let s7 = session_mailbox(&map, "s7");
        assert!(s7.absorb_wake());
        assert!(!s7.absorb_wake());
        let s8 = session_mailbox(&map, "s8");
        assert!(s8.absorb_wake());
        assert!(!s8.absorb_wake());
        assert_eq!(super::EV_CHUNK_READY, 1);
        assert_eq!(super::EVENT_CHUNK_READY, "llm/chunk-ready");

        assert!(
            handle_chunk_ready(br#"{"sessionId": "s7"}"#, &map)
                .expect_err("missing generation id")
                .contains("llm/chunk-ready payload is invalid")
        );
    }

    #[test]
    fn tools_settled_fans_the_wake_out_to_every_session() {
        let map = empty_map();
        // Both mailboxes exist before the event (the driver contacts its
        // mailbox at session start).
        let s7 = session_mailbox(&map, "s7");
        let s8 = session_mailbox(&map, "s8");

        handle_tools_settled(br#"{"token": 7}"#, &map).expect("notification");

        // No session routing in the payload, so both parked drivers get
        // the wake; each consumes it one-shot.
        assert!(s7.absorb_wake());
        assert!(!s7.absorb_wake());
        assert!(s8.absorb_wake());
        assert!(!s8.absorb_wake());
        assert_eq!(super::EV_TOOLS_SETTLED, 2);
        assert_eq!(super::EVENT_TOOLS_SETTLED, "tools/settled");

        assert!(
            handle_tools_settled(br#"{"sessionId": "s7"}"#, &map)
                .expect_err("missing token")
                .contains("tools/settled payload is invalid")
        );
    }

    #[test]
    fn mailboxes_carry_the_activation_outbound_seam() {
        let map = empty_map();
        let first = session_mailbox(&map, "s1");
        let again = session_mailbox(&map, "s1");
        assert!(Arc::ptr_eq(&first, &again));
        let _outbound = first.outbound();
        let _outbound_two = session_mailbox(&map, "s2").outbound();
    }

    #[test]
    fn shutdown_wakes_and_joins_the_driver_thread() {
        let map = empty_map();
        let mailbox = session_mailbox(&map, "s1");
        let parked = Arc::clone(&mailbox);
        let driver = std::thread::spawn(move || {
            // The wait shape the driver body uses: park on the mailbox's
            // single wake condition until shutdown is requested (private
            // field access is legal inside this module tree).
            let mut guard = parked.inner.lock().expect("driver lock");
            while !guard.shutdown {
                guard = parked.wake.wait(guard).expect("driver wait");
            }
            drop(guard);
        });
        let mut drivers = HashMap::new();
        drivers.insert("s1".to_owned(), driver);
        let drivers = Mutex::new(drivers);
        shutdown_and_join(&map, &drivers);
        assert!(mailbox.is_shutdown());
        assert_eq!(mailbox.drain_commands(), [] as [super::InboundCommand; 0]);
    }
    #[test]
    fn service_face_constants_match_the_wire_table() {
        use super::{
            METHOD_CANCEL, METHOD_DESCRIBE, METHOD_FOLLOWUP, METHOD_INJECT, METHOD_SEND,
            METHOD_STATUS, METHOD_STEER, SERVICE_NAME,
        };
        use fr_wire::services::agent as wire;
        assert_eq!(SERVICE_NAME, wire::SERVICE_NAME);
        assert_eq!(METHOD_SEND, wire::METHOD_SEND);
        assert_eq!(METHOD_STEER, wire::METHOD_STEER);
        assert_eq!(METHOD_INJECT, wire::METHOD_INJECT);
        assert_eq!(METHOD_FOLLOWUP, wire::METHOD_FOLLOWUP);
        assert_eq!(METHOD_CANCEL, wire::METHOD_CANCEL);
        assert_eq!(METHOD_DESCRIBE, wire::METHOD_DESCRIBE);
        assert_eq!(METHOD_STATUS, wire::METHOD_STATUS);
    }

    /// The query face carries the declared route as additive fields, and
    /// omits them while unset (the dsh `agent.options` fallback facts).
    #[test]
    fn status_reply_carries_the_declared_route() {
        let map = empty_map();
        let mailbox = session_mailbox(&map, "s1");
        mailbox.set_route(Some("deepseek".to_owned()), Some("m1".to_owned()));
        let reply = dispatch(METHOD_STATUS, br#"{"sessionId":"s1"}"#, &map).expect("status");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(reply["status"], "idle");
        assert_eq!(reply["provider"], "deepseek");
        assert_eq!(reply["model"], "m1");

        let unset = session_mailbox(&map, "s2");
        unset.set_route(None, None);
        let reply = dispatch(METHOD_STATUS, br#"{"sessionId":"s2"}"#, &map).expect("status");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(reply["status"], "idle");
        assert!(reply.get("provider").is_none());
        assert!(reply.get("model").is_none());
    }

    /// The whenIdle fence folds scheduled work on both legs: an undrained
    /// inbound command and an inbox message awaiting a turn boundary's
    /// claim each answer Running (the settlement-notice closing-message
    /// race — the runner's fence must not settle between the driver
    /// draining the command and the claim).
    #[test]
    fn popped_commands_stay_visible_until_their_effect_commits() {
        let map = empty_map();
        let mailbox = session_mailbox(&map, "s1");
        mailbox.enqueue(InboundCommand::MaintenanceEnd);
        assert!(mailbox.has_commands());
        let popped = mailbox.pop_command().expect("one queued command");
        assert!(
            matches!(popped, InboundCommand::MaintenanceEnd),
            "pop returns the queued command"
        );
        assert!(
            mailbox.has_commands(),
            "the popped command stays visible while its effect is in flight"
        );
        mailbox.command_applied();
        assert!(
            !mailbox.has_commands(),
            "applying clears the in-flight slot"
        );

        // The query face folds the in-flight command into Running: the
        // whenIdle fence must never see scheduled work as drained
        // mid-handoff (the settlement-notice teardown race).
        mailbox.enqueue(InboundCommand::MaintenanceEnd);
        let _popped = mailbox.pop_command().expect("one queued command");
        let reply = dispatch(METHOD_STATUS, br#"{"sessionId":"s1"}"#, &map).expect("status");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(reply["status"], "running");
        mailbox.command_applied();
    }

    #[test]
    fn status_query_folds_commands_and_inbox_pending_into_running() {
        use fr_wire::content::RawObject;
        use fr_wire::ids::MessageId;
        use fr_wire::message::{KnownMessage, KnownMessageSource, MessageSource};

        fn probe_user_message() -> Message {
            Message::Known(Box::new(KnownMessage::User {
                id: MessageId::new("m-probe".to_owned()),
                content: vec![],
                source: MessageSource::Known(KnownMessageSource::User {
                    extra: RawObject::new(),
                }),
                extra: RawObject::new(),
            }))
        }

        let map = empty_map();
        let mailbox = session_mailbox(&map, "s1");
        let reply = dispatch(METHOD_STATUS, br#"{"sessionId":"s1"}"#, &map).expect("status");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(reply["status"], "idle");

        // The mailbox leg: a queued command holds the answer at Running.
        mailbox.enqueue(InboundCommand::Input {
            target: InboxTarget::NextTurn,
            message: probe_user_message(),
            wakeup: false,
        });
        let reply = dispatch(METHOD_STATUS, br#"{"sessionId":"s1"}"#, &map).expect("status");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(reply["status"], "running");

        // The inbox leg: once the driver drained the command and
        // published the splice, the pending inbox count alone keeps the
        // answer at Running until the turn boundary claims the message.
        mailbox.drain_commands();
        mailbox
            .pending_inbox_handle()
            .store(1, std::sync::atomic::Ordering::Release);
        let reply = dispatch(METHOD_STATUS, br#"{"sessionId":"s1"}"#, &map).expect("status");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(reply["status"], "running");
    }

    /// The remote maintenance window: begin mints the capability token,
    /// poll answers the abort flag the cancel arm sets, end closes and
    /// rides the convergence command, and stale tokens fail closed.
    #[test]
    fn maintenance_window_faces_pin_the_wire_semantics() {
        let map = empty_map();
        let mailbox = session_mailbox(&map, "s1");

        let reply =
            dispatch(METHOD_MAINTENANCE_BEGIN, br#"{"sessionId":"s1"}"#, &map).expect("begin");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        let token = reply["token"].as_str().expect("token").to_owned();

        let reply = dispatch(
            METHOD_MAINTENANCE_POLL,
            format!(r#"{{"sessionId":"s1","token":"{token}"}}"#)
                .into_bytes()
                .as_slice(),
            &map,
        )
        .expect("poll");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(reply["aborted"], false);

        mailbox.mark_window_aborted();
        let reply = dispatch(
            METHOD_MAINTENANCE_POLL,
            format!(r#"{{"sessionId":"s1","token":"{token}"}}"#)
                .into_bytes()
                .as_slice(),
            &map,
        )
        .expect("poll after cancel");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(reply["aborted"], true);

        dispatch(
            METHOD_MAINTENANCE_END,
            format!(r#"{{"sessionId":"s1","token":"{token}"}}"#)
                .into_bytes()
                .as_slice(),
            &map,
        )
        .expect("end");
        let drained = mailbox.drain_commands();
        assert_eq!(drained.len(), 1, "the convergence command rides the queue");
        assert!(matches!(drained[0], InboundCommand::MaintenanceEnd));

        let error = dispatch(
            METHOD_MAINTENANCE_END,
            format!(r#"{{"sessionId":"s1","token":"{token}"}}"#)
                .into_bytes()
                .as_slice(),
            &map,
        )
        .expect_err("stale end");
        assert_eq!(error, "no matching maintenance window");
        let error = dispatch(
            METHOD_MAINTENANCE_POLL,
            format!(r#"{{"sessionId":"s1","token":"{token}"}}"#)
                .into_bytes()
                .as_slice(),
            &map,
        )
        .expect_err("stale poll");
        assert_eq!(error, "no matching maintenance window");
    }

    /// The busy rejection is verbatim while a turn runs (the dsh
    /// `runMaintenance` throw).
    #[test]
    fn maintenance_begin_refuses_while_a_turn_runs() {
        let map = empty_map();
        let mailbox = session_mailbox(&map, "s1");
        let outbound = Outbound::new(HostExports {
            grant: crate::outbound::quiet_grant,
            dispatch: crate::outbound::identity_dispatch,
            host_handle: std::ptr::null_mut(),
            require: quiet_require,
            emit: quiet_emit,
            realm_spawn: fr_wire::vtable::realm_stubs::spawn,
            realm_retire: fr_wire::vtable::realm_stubs::retire,
            realm_require: fr_wire::vtable::realm_stubs::require,
            ..fr_wire::vtable::inert_host_exports()
        });
        let events = crate::agent_events::AgentEvents::new(
            outbound,
            std::sync::Arc::new(|_warning: &str| {}),
        );
        let cell = mailbox.status_cell();
        let _machine = crate::phase::PhaseMachine::new(
            "s1",
            crate::phase::Phase::Running {
                abort: crate::phase::AbortLatch::new(),
                turn: 1,
                step: 0,
                wake_requested: false,
            },
            std::sync::Arc::new(events),
            std::sync::Arc::clone(&cell),
        );
        let error =
            dispatch(METHOD_MAINTENANCE_BEGIN, br#"{"sessionId":"s1"}"#, &map).expect_err("busy");
        assert_eq!(error, "agent \"s1\" already has active work");
    }
    // --- lifecycle arms: real serve round trips against the real
    // fr-session dispatch (the session_client integration judgment).

    /// Removes the lifecycle integration tests' temporary backend root.
    struct LifecycleTempRoot(std::path::PathBuf);

    impl Drop for LifecycleTempRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Routes one require into the real fr-session service dispatch
    /// (the `session_client` integration judgment).
    unsafe extern "C" fn real_persistence_require(
        host: *mut c_void,
        _service: *const u8,
        _service_len: usize,
        method: u32,
        in_data: *const u8,
        in_len: usize,
        out_buf: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the handle aliases the test-owned service box.
        let service = unsafe { &*(host.cast::<Mutex<fr_session::service::SessionService>>()) };
        // SAFETY: the payload slice is valid for this call per the vtable
        // contract.
        let payload = unsafe { std::slice::from_raw_parts(in_data, in_len) };
        let mut service = service.lock().expect("service lock");
        match fr_session::service::dispatch(method, payload, &mut service) {
            Ok(reply) => {
                // SAFETY: the caller-owned buffer contract.
                if unsafe { dougong_abi::write_out(&reply, out_buf, cap, out_len) } {
                    STATUS_OK
                } else {
                    dougong_abi::STATUS_CAPACITY
                }
            }
            Err(text) => {
                let body = serde_json::json!({ "error": text }).to_string();
                // SAFETY: same caller-owned buffer contract.
                let _ = unsafe { dougong_abi::write_out(body.as_bytes(), out_buf, cap, out_len) };
                STATUS_FAILED
            }
        }
    }

    /// The lifecycle dispatch double type.
    type LifecycleDispatch = unsafe extern "C" fn(
        *mut c_void,
        *const u8,
        usize,
        u32,
        *const u8,
        usize,
        *mut u8,
        usize,
        *mut usize,
    ) -> i32;

    /// Builds the shell state over a real fr-session service (the raw
    /// service box stays alive for the driver thread's requires; the
    /// caller reclaims it after joining the driver).
    fn lifecycle_state(
        root: &std::path::Path,
    ) -> (ShellState, *mut Mutex<fr_session::service::SessionService>) {
        lifecycle_state_with_dispatch(root, crate::outbound::identity_dispatch)
    }

    /// [`lifecycle_state`] with a chosen kernel-dispatch vtable entry.
    fn lifecycle_state_with_dispatch(
        root: &std::path::Path,
        dispatch: LifecycleDispatch,
    ) -> (ShellState, *mut Mutex<fr_session::service::SessionService>) {
        let mut vocabulary = fr_session::vocabulary::EventVocabulary::core();
        vocabulary
            .declare(&["agent/inbox/spliced".to_owned()])
            .expect("declare the loop's extension type");
        let service = fr_session::service::SessionService::new(
            root,
            vocabulary,
            Arc::new(|| 1_700_000_000_000_i64),
            Arc::new(|_warning: String| {}),
        )
        .expect("assemble the real service");
        let service = Box::new(Mutex::new(service));
        let handle = Box::into_raw(service);
        let outbound = Outbound::new(HostExports {
            grant: crate::outbound::quiet_grant,
            dispatch,
            host_handle: handle.cast::<c_void>(),
            require: real_persistence_require,
            emit: quiet_emit,
            realm_spawn: fr_wire::vtable::realm_stubs::spawn,
            realm_retire: fr_wire::vtable::realm_stubs::retire,
            realm_require: fr_wire::vtable::realm_stubs::require,
            ..fr_wire::vtable::inert_host_exports()
        });
        // The lifecycle integration tests exercise the realm-local arms:
        // adopt the child role up front so CREATE/RESUME serve locally
        // (the parent arm is covered by the scripted-realm tests below).
        let state = ShellState::new(outbound);
        realm_adopt_handshake(&state, crate::realm_parent::REALM_ADOPT_PAYLOAD)
            .expect("adopt the child role");
        (state, handle)
    }

    /// Events recorded by [`recording_lifecycle_dispatch`].
    static LIFECYCLE_DISPATCHED: Mutex<Vec<(String, u32, serde_json::Value)>> =
        Mutex::new(Vec::new());

    /// A recording identity dispatch: records `(event, mode, payload)` and
    /// echoes the payload as the untouched chain value.
    unsafe extern "C" fn recording_lifecycle_dispatch(
        _host: *mut c_void,
        event: *const u8,
        event_len: usize,
        mode: u32,
        payload: *const u8,
        payload_len: usize,
        out_buf: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the vtable contract provides readable event and payload
        // slices and a caller-owned out-buffer.
        let event_name =
            unsafe { String::from_utf8_lossy(std::slice::from_raw_parts(event, event_len)) }
                .into_owned();
        // SAFETY: payload is readable for payload_len bytes per the vtable contract.
        let payload_bytes = unsafe { std::slice::from_raw_parts(payload, payload_len) };
        let payload_value: serde_json::Value =
            serde_json::from_slice(payload_bytes).unwrap_or(serde_json::Value::Null);
        LIFECYCLE_DISPATCHED
            .lock()
            .expect("dispatch log lock")
            .push((event_name, mode, payload_value));
        // SAFETY: caller-owned buffer contract.
        if unsafe { dougong_abi::write_out(payload_bytes, out_buf, cap, out_len) } {
            STATUS_OK
        } else {
            dougong_abi::STATUS_CAPACITY
        }
    }

    #[test]
    fn create_and_resume_publish_agent_created_serial_events() {
        let root = std::env::temp_dir().join(format!(
            "fr-agent-loop-created-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let _guard = LifecycleTempRoot(root.clone());
        LIFECYCLE_DISPATCHED
            .lock()
            .expect("dispatch log lock")
            .clear();
        let (state, service) = lifecycle_state_with_dispatch(&root, recording_lifecycle_dispatch);
        let create = serde_json::json!({
            "sessionId": "s-created",
            "cwd": "/repo",
            "provider": "deepseek-official",
            "model": "deepseek-chat",
        });
        dispatch_lifecycle(METHOD_CREATE, create.to_string().as_bytes(), &state)
            .expect("the create arm serves")
            .expect("the create arm succeeds");
        lifecycle_teardown(&state, service);
        let startup = LIFECYCLE_DISPATCHED
            .lock()
            .expect("dispatch log lock")
            .iter()
            .find(|(event, mode, payload)| {
                event == "agent/created"
                    && *mode == crate::outbound::SERIAL_MODE
                    && payload["sessionId"] == "s-created"
            })
            .cloned()
            .expect("create dispatches agent/created");
        assert_eq!(startup.2["source"], "startup");

        LIFECYCLE_DISPATCHED
            .lock()
            .expect("dispatch log lock")
            .clear();
        let (state, service) = lifecycle_state_with_dispatch(&root, recording_lifecycle_dispatch);
        dispatch_lifecycle(METHOD_RESUME, br#"{"sessionId":"s-created"}"#, &state)
            .expect("the resume arm serves")
            .expect("the resume arm succeeds");
        lifecycle_teardown(&state, service);
        let resumed = LIFECYCLE_DISPATCHED
            .lock()
            .expect("dispatch log lock")
            .iter()
            .find(|(event, mode, payload)| {
                event == "agent/created"
                    && *mode == crate::outbound::SERIAL_MODE
                    && payload["sessionId"] == "s-created"
            })
            .cloned()
            .expect("resume dispatches agent/created");
        assert_eq!(resumed.2["source"], "resume");
    }

    /// A dispatch double that fails every call (the listener-failure arm).
    unsafe extern "C" fn failing_lifecycle_dispatch(
        _host: *mut c_void,
        _event: *const u8,
        _event_len: usize,
        _mode: u32,
        _payload: *const u8,
        _payload_len: usize,
        _out_buf: *mut u8,
        _cap: usize,
        _out_len: *mut usize,
    ) -> i32 {
        dougong_abi::STATUS_FAILED
    }

    #[test]
    fn create_dispatch_failure_rolls_back_the_attached_driver() {
        let root = std::env::temp_dir().join(format!(
            "fr-agent-loop-created-rollback-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let _guard = LifecycleTempRoot(root.clone());
        let (state, service) = lifecycle_state_with_dispatch(&root, failing_lifecycle_dispatch);
        let create = serde_json::json!({
            "sessionId": "s-failed",
            "cwd": "/repo",
            "provider": "deepseek-official",
            "model": "deepseek-chat",
        });
        let outcome = dispatch_lifecycle(METHOD_CREATE, create.to_string().as_bytes(), &state)
            .expect("the create arm serves");
        assert!(
            outcome.is_err(),
            "the agent/created dispatch failure propagates"
        );
        assert!(
            state
                .drivers
                .lock()
                .expect("driver registry lock")
                .is_empty(),
            "the failed create leaves no live driver behind"
        );
        assert!(
            state
                .sessions
                .sessions
                .lock()
                .expect("session map lock")
                .is_empty(),
            "the failed create drops the session mailbox"
        );
        lifecycle_teardown(&state, service);
    }

    /// Shuts the session's driver down and joins it, then reclaims the
    /// raw service box (the v3 thread discipline in test form).
    fn lifecycle_teardown(
        state: &ShellState,
        service: *mut Mutex<fr_session::service::SessionService>,
    ) {
        let mailboxes: Vec<_> = state
            .sessions
            .sessions
            .lock()
            .expect("session map lock")
            .values()
            .cloned()
            .collect();
        for mailbox in mailboxes {
            mailbox.request_shutdown();
        }
        let handles: Vec<_> = state
            .drivers
            .lock()
            .expect("driver registry lock")
            .drain()
            .map(|(_id, handle)| handle)
            .collect();
        for handle in handles {
            let _ = handle.join();
        }
        // The detached preset-mount threads hold the copied vtable too;
        // production teardown joins them, so this helper must do the same
        // before reclaiming the raw service box (otherwise a late mount
        // require dereferences freed memory and aborts the test process).
        state
            .mount_shutdown
            .store(true, std::sync::atomic::Ordering::Release);
        let mounts: Vec<_> =
            std::mem::take(&mut *state.mount_handles.lock().expect("mount handles lock"));
        for handle in mounts {
            let _ = handle.join();
        }
        // SAFETY: every vtable user joined above; reclaimed exactly once.
        drop(unsafe { Box::from_raw(service) });
    }

    /// The CREATE arm: persistence create, driver spawn, the reply's
    /// session-handle face, and the liveness flip (spec: create 臂建会话
    /// 并 spawn 驱动).
    #[test]
    fn create_arm_spawns_a_session_driver() {
        let root = std::env::temp_dir().join(format!(
            "fr-agent-loop-b3-create-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let _guard = LifecycleTempRoot(root.clone());
        let (state, service) = lifecycle_state(&root);

        let payload = serde_json::json!({
            "sessionId": "s1",
            "cwd": "/repo",
            "provider": "deepseek-official",
            "model": "deepseek-chat",
        });
        let reply = dispatch_lifecycle(METHOD_CREATE, payload.to_string().as_bytes(), &state)
            .expect("the create arm serves")
            .expect("the create arm succeeds");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("reply json");
        assert_eq!(reply["sessionId"], "s1");

        let live = dispatch_lifecycle(METHOD_LIVE, br#"{"sessionId":"s1"}"#, &state)
            .expect("the live arm serves")
            .expect("the live arm succeeds");
        let live: serde_json::Value = serde_json::from_slice(&live).expect("live json");
        assert_eq!(live["live"], true);

        // The mailbox attached at the spawn; the registry holds the
        // thread and the persistence store holds the session.
        assert!(
            state
                .sessions
                .sessions
                .lock()
                .expect("session map lock")
                .contains_key("s1")
        );
        let store_read = {
            // SAFETY: the raw service box aliases the vtable handle; it
            // outlives this read (reclaimed in `lifecycle_teardown`).
            let service_ref = unsafe { &*service };
            let mut service = service_ref.lock().expect("service lock");
            fr_session::service::dispatch(
                fr_session::service::METHOD_SESSION_READ,
                br#"{"id":"s1"}"#,
                &mut service,
            )
            .expect("the created session is live in the store")
        };
        let store_read: serde_json::Value = serde_json::from_slice(&store_read).expect("read json");
        assert_eq!(store_read["header"]["cwd"], "/repo");
        let cold_read = {
            // SAFETY: the raw service box aliases the vtable handle; it
            // outlives this read (reclaimed in `lifecycle_teardown`).
            let service_ref = unsafe { &*service };
            let mut service = service_ref.lock().expect("service lock");
            fr_session::service::dispatch(
                fr_session::service::METHOD_PERSISTED_COLD_READ,
                br#"{"id":"s1"}"#,
                &mut service,
            )
            .expect("the create flush materializes the stored log")
        };
        let cold_read: serde_json::Value =
            serde_json::from_slice(&cold_read).expect("cold read json");
        assert_eq!(
            cold_read["log"]["header"]["id"], "s1",
            "create flushes the session header before returning"
        );

        lifecycle_teardown(&state, service);
    }

    /// The LIVE probe reports not-live for an unknown id and mints no
    /// mailbox entry (spec: live 探测不建邮箱).
    #[test]
    fn live_probe_reports_without_creating_mailboxes() {
        let state = ShellState::new(quiet_outbound());
        let reply = dispatch_lifecycle(METHOD_LIVE, br#"{"sessionId":"ghost"}"#, &state)
            .expect("the live arm serves")
            .expect("the live arm succeeds");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("live json");
        assert_eq!(reply["live"], false);
        assert!(
            state
                .sessions
                .sessions
                .lock()
                .expect("session map lock")
                .is_empty()
        );
    }

    /// The batch liveness arm answers every asked id with the single
    /// probe's rule and mints no mailbox either.
    #[test]
    fn live_set_answers_the_whole_candidacy_list_without_mailboxes() {
        let state = ShellState::new(quiet_outbound());
        let reply = dispatch_lifecycle(
            METHOD_LIVE_SET,
            br#"{"sessionIds":["ghost","other"]}"#,
            &state,
        )
        .expect("the live-set arm serves")
        .expect("the live-set arm succeeds");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("live-set json");
        assert_eq!(
            reply["live"],
            serde_json::json!({ "ghost": false, "other": false })
        );
        assert!(
            state
                .sessions
                .sessions
                .lock()
                .expect("session map lock")
                .is_empty(),
            "the batch probe creates no mailbox"
        );
    }

    /// The RESUME arm: adopt a persisted session from a previous
    /// process (a first service instance seeded the backend and torn
    /// down), restore over its log, spawn the driver, and read the
    /// seeded history back (spec: resume 臂接续持久化会话).
    #[test]
    fn resume_arm_adopts_the_persisted_session() {
        let root = std::env::temp_dir().join(format!(
            "fr-agent-loop-b3-resume-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let _guard = LifecycleTempRoot(root.clone());
        let mut vocabulary = fr_session::vocabulary::EventVocabulary::core();
        vocabulary
            .declare(&["agent/inbox/spliced".to_owned()])
            .expect("declare the loop's extension type");

        // The previous process: create the session with its cwd, append
        // one user message, and release every write claim.
        {
            let service = fr_session::service::SessionService::new(
                &root,
                vocabulary.clone(),
                Arc::new(|| 1_700_000_000_000_i64),
                Arc::new(|_warning: String| {}),
            )
            .expect("assemble the seeding service");
            let mut service = service;
            fr_session::service::dispatch(
                fr_session::service::METHOD_SESSION_CREATE,
                br#"{"id":"r1","meta":{"cwd":"/repo"}}"#,
                &mut service,
            )
            .expect("seed create");
            fr_session::service::dispatch(
                fr_session::service::METHOD_SESSION_APPEND,
                br#"{"id":"r1","type":"user/message","data":{"role":"user","id":"usr-1","content":[{"type":"text","text":"seed"}],"source":{"kind":"user"}},"surfaceOp":"append"}"#,
                &mut service,
            )
            .expect("seed append");
            service.teardown().expect("release the write claims");
        }

        let (state, service) = lifecycle_state(&root);
        let reply = dispatch_lifecycle(METHOD_RESUME, br#"{"sessionId":"r1"}"#, &state)
            .expect("the resume arm serves")
            .expect("the resume arm succeeds");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("reply json");
        assert_eq!(reply["sessionId"], "r1");

        let live = dispatch_lifecycle(METHOD_LIVE, br#"{"sessionId":"r1"}"#, &state)
            .expect("the live arm serves")
            .expect("the live arm succeeds");
        let live: serde_json::Value = serde_json::from_slice(&live).expect("live json");
        assert_eq!(live["live"], true);

        // The adopted session's seeded history reads back through the
        // same face the driver folded at construction.
        let read = {
            // SAFETY: the raw service box aliases the vtable handle; it
            // outlives this read (reclaimed in `lifecycle_teardown`).
            let service_ref = unsafe { &*service };
            let mut service = service_ref.lock().expect("service lock");
            fr_session::service::dispatch(
                fr_session::service::METHOD_SESSION_READ,
                br#"{"id":"r1"}"#,
                &mut service,
            )
            .expect("the adopted session is live in the store")
        };
        let read: serde_json::Value = serde_json::from_slice(&read).expect("read json");
        // The seeded user message plus the ordinary end-seed marker the dsh
        // restore constructor appends to a resumed log whose tail is not
        // already a marker (PRD REQ-FR-SESSION: the marker is what the
        // compaction stale-owner and permission-preset folds consume).
        assert_eq!(read["total"], 2);
        assert_eq!(read["header"]["cwd"], "/repo");
        assert_eq!(read["events"][0]["data"]["id"], "usr-1");
        assert_eq!(read["events"][1]["type"], "session/end-seed");

        // A second RESUME refuses before any I/O (the registry guard's
        // dsh verbatim replacement text).
        let error = dispatch_lifecycle(METHOD_RESUME, br#"{"sessionId":"r1"}"#, &state)
            .expect("the resume arm serves")
            .expect_err("the second resume refuses");
        assert_eq!(error, "agent \"r1\" is already registered");

        lifecycle_teardown(&state, service);
    }

    // --- Parent-activation faces: the scripted realm host drives the
    // realm_spawn/adopt/route chain without a real dylib (the 18e
    // fiber_realm ruling's test double).

    /// One recorded `realm_require`: (realm, service, method, payload).
    type RecordedRequire = (u64, String, u32, Vec<u8>);

    /// The scripted host side of the ABI v6 realm entries: records every
    /// spawn/require/retire and answers the adopt handshake plus one
    /// scripted lifecycle reply per realm.
    struct RealmFake {
        spawns: Mutex<Vec<(u64, String)>>,
        requires: Mutex<Vec<RecordedRequire>>,
        retires: Mutex<Vec<u64>>,
        /// The realm label handed out for `realm == 0` spawns.
        next_realm: std::sync::atomic::AtomicU64,
        /// When set, the routed lifecycle call answers `STATUS_FAILED`.
        fail_routed_lifecycle: bool,
    }

    impl RealmFake {
        fn new() -> Self {
            Self {
                spawns: Mutex::new(Vec::new()),
                requires: Mutex::new(Vec::new()),
                retires: Mutex::new(Vec::new()),
                next_realm: std::sync::atomic::AtomicU64::new(41),
                fail_routed_lifecycle: false,
            }
        }

        fn spawns(&self) -> Vec<(u64, String)> {
            self.spawns.lock().expect("spawns lock").clone()
        }

        fn requires(&self) -> Vec<RecordedRequire> {
            self.requires.lock().expect("requires lock").clone()
        }

        fn retires(&self) -> Vec<u64> {
            self.retires.lock().expect("retires lock").clone()
        }
    }

    unsafe extern "C" fn fake_realm_spawn(
        host: *mut c_void,
        realm: u64,
        path: *const u8,
        path_len: usize,
        _config: *const u8,
        _config_len: usize,
        out_buf: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the handle aliases the test-owned fake; the payload
        // slice is valid for this call per the vtable contract.
        let fake = unsafe { &*(host.cast::<RealmFake>()) };
        // SAFETY: the path pointer is readable for `path_len` bytes per
        // the vtable contract.
        let path = unsafe { std::str::from_utf8(std::slice::from_raw_parts(path, path_len)) }
            .expect("utf-8 path")
            .to_owned();
        fake.spawns.lock().expect("spawns lock").push((realm, path));
        let realm = if realm == 0 {
            fake.next_realm
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        } else {
            realm
        };
        let body = format!(r#"{{"realm":{realm},"child":3,"state":"active"}}"#);
        // SAFETY: the caller-owned buffer contract.
        if unsafe { write_out(body.as_bytes(), out_buf, cap, out_len) } {
            STATUS_OK
        } else {
            dougong_abi::STATUS_CAPACITY
        }
    }

    unsafe extern "C" fn fake_realm_require(
        host: *mut c_void,
        realm: u64,
        service: *const u8,
        service_len: usize,
        method: u32,
        in_data: *const u8,
        in_len: usize,
        out_buf: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: same aliasing and slice contract as `fake_realm_spawn`.
        let fake = unsafe { &*(host.cast::<RealmFake>()) };
        // SAFETY: the service pointer is readable for `service_len`
        // bytes per the vtable contract.
        let service =
            unsafe { std::str::from_utf8(std::slice::from_raw_parts(service, service_len)) }
                .expect("utf-8 service")
                .to_owned();
        // SAFETY: the payload pointer is readable for `in_len` bytes per
        // the vtable contract.
        let payload = unsafe { std::slice::from_raw_parts(in_data, in_len) }.to_vec();
        fake.requires
            .lock()
            .expect("requires lock")
            .push((realm, service, method, payload));
        let body = if method == METHOD_REALM_ADOPT {
            r#"{"adopted":true}"#.to_owned()
        } else if fake.fail_routed_lifecycle {
            let _ = fake;
            return STATUS_FAILED;
        } else {
            r#"{"sessionId":"s1"}"#.to_owned()
        };
        // SAFETY: the caller-owned buffer contract.
        if unsafe { write_out(body.as_bytes(), out_buf, cap, out_len) } {
            STATUS_OK
        } else {
            dougong_abi::STATUS_CAPACITY
        }
    }

    unsafe extern "C" fn fake_realm_retire(host: *mut c_void, child: u64) -> i32 {
        // SAFETY: the handle aliases the test-owned fake.
        let fake = unsafe { &*(host.cast::<RealmFake>()) };
        fake.retires.lock().expect("retires lock").push(child);
        STATUS_OK
    }

    /// Builds one parent-role shell state over the scripted realm host.
    fn parent_state(fake: &'static RealmFake) -> ShellState {
        let outbound = Outbound::new(HostExports {
            grant: crate::outbound::quiet_grant,
            dispatch: crate::outbound::noop_dispatch,
            host_handle: std::ptr::from_ref(fake).cast_mut().cast::<c_void>(),
            require: quiet_require,
            emit: quiet_emit,
            realm_spawn: fake_realm_spawn,
            realm_retire: fake_realm_retire,
            realm_require: fake_realm_require,
            ..fr_wire::vtable::inert_host_exports()
        });
        ShellState::new(outbound)
    }

    /// The parent CREATE chain: adopt the role, spawn the own artifact
    /// into a fresh realm, handshake the child, route the original CREATE
    /// call, and register the session's realm (spec: 每会话循环 fiber
    /// 置于会话 realm — the driver runs inside the spawned realm's child).
    #[test]
    fn create_spawns_the_driver_in_its_own_realm() {
        let fake = Box::leak(Box::new(RealmFake::new()));
        let state = parent_state(fake);
        let payload = serde_json::json!({
            "sessionId": "s1",
            "cwd": "/repo",
            "provider": "deepseek-official",
            "model": "deepseek-chat",
        });
        let reply =
            parent_lifecycle_arm(&state, payload.to_string().as_bytes(), LifecycleArm::Create)
                .expect("the parent create arm succeeds");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("reply json");
        assert_eq!(reply["sessionId"], "s1");

        // The spawn asked for a fresh realm and the own-artifact path.
        let spawns = fake.spawns();
        assert_eq!(spawns.len(), 1);
        assert_eq!(spawns[0].0, 0, "realm 0 asks the host for a fresh label");
        assert!(
            spawns[0].1.ends_with("libfr_agent_loop.so"),
            "the spawn carries the own artifact path"
        );

        // The realm calls went to the spawned realm: handshake first,
        // then the routed CREATE with the original payload.
        let requires = fake.requires();
        assert_eq!(requires.len(), 2);
        assert_eq!(requires[0].0, 41, "the fresh realm label answers the calls");
        assert_eq!(requires[0].1, "agent");
        assert_eq!(requires[0].2, METHOD_REALM_ADOPT);
        assert_eq!(requires[1].2, METHOD_CREATE);
        assert_eq!(
            requires[1].3,
            payload.to_string().into_bytes(),
            "the routed call carries the original payload"
        );

        // The parent adopted the Parent role, registered the realm, and
        // answers LIVE from the registry without minting mailboxes.
        assert_eq!(super::current_role(&state.shared), Role::Parent);
        let live = dispatch_lifecycle(METHOD_LIVE, br#"{"sessionId":"s1"}"#, &state)
            .expect("the live arm serves")
            .expect("the live arm succeeds");
        let live: serde_json::Value = serde_json::from_slice(&live).expect("live json");
        assert_eq!(live["live"], true);
        let ghost = dispatch_lifecycle(METHOD_LIVE, br#"{"sessionId":"ghost"}"#, &state)
            .expect("the live arm serves")
            .expect("the live arm succeeds");
        let ghost: serde_json::Value = serde_json::from_slice(&ghost).expect("ghost json");
        assert_eq!(ghost["live"], false);
    }

    /// The parent routes session methods into the session's realm with
    /// the original method number and payload; an unregistered session
    /// refuses with the registry text and no mailbox (spec: 会话方法按
    /// 会话 realm 路由).
    #[test]
    fn parent_routes_session_calls_into_the_realm() {
        let fake = Box::leak(Box::new(RealmFake::new()));
        let state = parent_state(fake);
        let payload = serde_json::json!({ "sessionId": "s1", "cwd": "/repo" });
        parent_lifecycle_arm(&state, payload.to_string().as_bytes(), LifecycleArm::Create)
            .expect("the parent create arm succeeds");

        let send = input_payload("task");
        dispatch_routed(METHOD_SEND, send.to_string().as_bytes(), &state).expect("routed send");
        let requires = fake.requires();
        let last = requires.last().expect("the routed send");
        assert_eq!(last.0, 41, "the call addresses the session realm");
        assert_eq!(last.1, "agent");
        assert_eq!(last.2, METHOD_SEND);
        assert_eq!(last.3, send.to_string().into_bytes());

        // The selection face routes the same way: a missing arm here used to
        // send the call to the parent's local session map, which holds no
        // driver for a realm child and answered `not registered` for a live
        // session (the web `selectModel` defect this table's omission caused).
        let options = serde_json::json!({
            "sessionId": "s1",
            "provider": "deepseek-official",
            "model": "deepseek-flash",
        });
        dispatch_routed(METHOD_SET_OPTIONS, options.to_string().as_bytes(), &state)
            .expect("routed set-options");
        let requires = fake.requires();
        let last = requires.last().expect("the routed set-options");
        assert_eq!(last.0, 41, "the call addresses the session realm");
        assert_eq!(last.2, METHOD_SET_OPTIONS);
        assert_eq!(last.3, options.to_string().into_bytes());

        let error = dispatch_routed(
            METHOD_SEND,
            br#"{"sessionId":"ghost","message":{"role":"user","id":"m","content":[{"type":"text","text":"hi"}],"source":{"kind":"user"}}}"#,
            &state,
        )
        .expect_err("an unregistered session refuses");
        assert_eq!(error, "agent \"ghost\" is not registered");
        assert!(
            state
                .sessions
                .sessions
                .lock()
                .expect("session map lock")
                .is_empty(),
            "the refusal mints no mailbox"
        );
    }

    /// A routed lifecycle failure disposes the child and leaves no realm
    /// residue (spec: 子创建失败清理子激活).
    #[test]
    fn failed_child_create_retires_the_child() {
        let fake = Box::leak(Box::new(RealmFake::new()));
        fake.fail_routed_lifecycle = true;
        let state = parent_state(fake);
        let payload = serde_json::json!({ "sessionId": "s1", "cwd": "/repo" });
        let error =
            parent_lifecycle_arm(&state, payload.to_string().as_bytes(), LifecycleArm::Create)
                .expect_err("the routed failure surfaces");
        assert!(
            error.contains("session realm lifecycle failed"),
            "the refusal names the routed leg: {error}"
        );
        assert_eq!(fake.retires(), vec![3], "the child handle is retired");
        assert!(
            state
                .shared
                .realms
                .lock()
                .expect("realm registry lock")
                .is_empty(),
            "no realm residue is registered"
        );
    }

    /// The live model-control face: present selection fields update the
    /// declared options and the query route facts; an unknown session
    /// refuses without minting a mailbox.
    #[test]
    fn set_options_updates_the_declared_route() {
        let map = empty_map();
        let _mailbox = session_mailbox(&map, "s1");
        let payload = serde_json::json!({
            "sessionId": "s1",
            "provider": "openai",
            "model": "gpt-x",
            "reasoningEffort": "high",
        });
        dispatch(METHOD_SET_OPTIONS, payload.to_string().as_bytes(), &map).expect("set options");
        let status: serde_json::Value = serde_json::from_slice(
            &dispatch(METHOD_STATUS, br#"{"sessionId":"s1"}"#, &map).expect("status"),
        )
        .expect("json");
        assert_eq!(status["provider"], "openai");
        assert_eq!(status["model"], "gpt-x");
        let error = dispatch(
            METHOD_SET_OPTIONS,
            br#"{"sessionId":"ghost","provider":"p","model":"m"}"#,
            &map,
        )
        .expect_err("unknown session refuses");
        assert_eq!(error, "agent \"ghost\" is not registered");
        assert!(
            !map.sessions
                .lock()
                .expect("session map lock")
                .contains_key("ghost"),
            "the refusal mints no mailbox"
        );
    }

    /// The follow-up selection pins exactly its turn and releases at the
    /// turn end (the M3 ACP pin contract).
    #[test]
    fn pinned_selection_lives_for_one_turn() {
        let map = empty_map();
        let mailbox = session_mailbox(&map, "s1");
        let message = user_message("pin");
        let id = crate::inbox::message_id(&message).expect("fixture message id");
        mailbox.queue_selection(
            id.as_str(),
            AgentOptions {
                provider: Some("p".to_owned()),
                model: Some("pinned".to_owned()),
                reasoning_effort: None,
                max_tokens: None,
            },
        );
        mailbox.pin_selection(2, std::slice::from_ref(&message));
        let pinned = mailbox.pinned_selection(2).expect("pinned");
        assert_eq!(pinned.model.as_deref(), Some("pinned"));
        assert!(mailbox.pinned_selection(1).is_none());
        mailbox.release_turn_selection(2);
        assert!(mailbox.pinned_selection(2).is_none());
    }

    /// The parent dispose retires the session realm and drops the
    /// registry entry; a second dispose fails closed.
    #[test]
    fn parent_dispose_retires_the_session_realm() {
        let fake = Box::leak(Box::new(RealmFake::new()));
        let state = parent_state(fake);
        let payload = serde_json::json!({ "sessionId": "s1", "cwd": "/repo" });
        parent_lifecycle_arm(&state, payload.to_string().as_bytes(), LifecycleArm::Create)
            .expect("create registers the realm");
        assert!(
            !state
                .shared
                .realms
                .lock()
                .expect("realm registry lock")
                .is_empty()
        );
        dispatch_lifecycle(METHOD_DISPOSE, br#"{"sessionId":"s1"}"#, &state)
            .expect("the dispose arm serves")
            .expect("dispose succeeds");
        assert_eq!(fake.retires(), vec![3], "the child handle is retired");
        assert!(
            state
                .shared
                .realms
                .lock()
                .expect("realm registry lock")
                .is_empty(),
            "the registry entry is dropped"
        );
        let error = dispatch_lifecycle(METHOD_DISPOSE, br#"{"sessionId":"s1"}"#, &state)
            .expect("the dispose arm serves")
            .expect_err("a second dispose refuses");
        assert_eq!(error, "agent \"s1\" is not registered");
    }

    /// Role adoption is fail-closed: an unadopted activation refuses
    /// session methods without minting mailboxes, the first CREATE adopts
    /// Parent, the first ADOPT adopts Child, and ADOPT refuses on any
    /// adopted role (spec: 未采用角色失败关闭).
    #[test]
    fn unadopted_activation_refuses_session_calls() {
        let state = ShellState::new(quiet_outbound());

        let error = dispatch_routed(
            METHOD_SEND,
            input_payload("early").to_string().as_bytes(),
            &state,
        )
        .expect_err("no role, no realm, no service");
        assert_eq!(error, "agent \"s1\" is not registered");
        assert_eq!(super::current_role(&state.shared), Role::Undefined);
        assert!(
            state
                .sessions
                .sessions
                .lock()
                .expect("session map lock")
                .is_empty()
        );

        // The first CREATE adopts Parent before any leg can refuse; in
        // this test environment the artifact search may still resolve
        // (the workspace builds the real dylib next to the test binary),
        // so the refusal leg is environment-dependent — the role is not.
        let error = dispatch_lifecycle(
            METHOD_CREATE,
            br#"{"sessionId":"s1","cwd":"/repo"}"#,
            &state,
        )
        .expect("the create arm serves")
        .expect_err("the arm refuses without a scripted realm host");
        assert_ne!(error, "");
        assert_eq!(
            super::current_role(&state.shared),
            Role::Parent,
            "the first create adopts Parent"
        );

        // ADOPT refuses on the adopted parent.
        let error = dispatch_lifecycle(METHOD_REALM_ADOPT, br#"{"role":"child"}"#, &state)
            .expect("the adopt arm serves")
            .expect_err("the parent refuses the handshake");
        assert!(error.contains("not served on the parent"));

        // A child adopted first serves CREATE locally (the lifecycle
        // integration tests cover that arm); a second ADOPT refuses.
        let child = ShellState::new(quiet_outbound());
        realm_adopt_handshake(&child, crate::realm_parent::REALM_ADOPT_PAYLOAD)
            .expect("the handshake adopts");
        assert_eq!(super::current_role(&child.shared), Role::Child);
        let error = dispatch_lifecycle(METHOD_REALM_ADOPT, br#"{"role":"child"}"#, &child)
            .expect("the adopt arm serves")
            .expect_err("the second handshake refuses");
        assert!(error.contains("already completed"));
        let error = dispatch_lifecycle(METHOD_REALM_ADOPT, br#"{"role":"parent"}"#, &child)
            .expect("the adopt arm serves")
            .expect_err("the wrong role word refuses");
        assert!(error.contains("\"parent\" is not supported"));
    }

    // --- Configured-agents startup wiring (36e): the production driver
    // over the scripted realm host, plus the setup/teardown thread
    // discipline.

    /// The startup-wiring host fake: the setup legs answer and record
    /// quietly; the emit and realm entries record for the assertions.
    struct StartupHost {
        grants: Mutex<Vec<(String, String)>>,
        requires: Mutex<Vec<(String, u32, Vec<u8>)>>,
        emits: Mutex<Vec<(String, Vec<u8>)>>,
        realm_requires: Mutex<Vec<RecordedRequire>>,
        next_realm: std::sync::atomic::AtomicU64,
    }

    impl StartupHost {
        fn new() -> Self {
            Self {
                grants: Mutex::new(Vec::new()),
                requires: Mutex::new(Vec::new()),
                emits: Mutex::new(Vec::new()),
                realm_requires: Mutex::new(Vec::new()),
                next_realm: std::sync::atomic::AtomicU64::new(41),
            }
        }
    }

    unsafe extern "C" fn startup_require(
        host: *mut c_void,
        service: *const u8,
        service_len: usize,
        method: u32,
        in_data: *const u8,
        in_len: usize,
        out_buf: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the handle aliases the test-owned fake; the slices are
        // valid for this call per the vtable contract.
        let fake = unsafe { &*(host.cast::<StartupHost>()) };
        // SAFETY: same slice contract as above.
        let service =
            unsafe { std::str::from_utf8(std::slice::from_raw_parts(service, service_len)) }
                .expect("utf-8 service")
                .to_owned();
        // SAFETY: same slice contract as above.
        let payload = unsafe { std::slice::from_raw_parts(in_data, in_len) }.to_vec();
        fake.requires
            .lock()
            .expect("requires lock")
            .push((service, method, payload));
        let body = "{}";
        // SAFETY: the caller-owned buffer contract.
        if unsafe { write_out(body.as_bytes(), out_buf, cap, out_len) } {
            STATUS_OK
        } else {
            dougong_abi::STATUS_CAPACITY
        }
    }

    unsafe extern "C" fn startup_grant(
        host: *mut c_void,
        target: *const u8,
        target_len: usize,
        granted: *const u8,
        granted_len: usize,
    ) -> i32 {
        // SAFETY: the handle aliases the test-owned fake; both name
        // slices are readable for their lengths per the vtable contract.
        let fake = unsafe { &*(host.cast::<StartupHost>()) };
        // SAFETY: same slice contract as above.
        let target = unsafe { std::str::from_utf8(std::slice::from_raw_parts(target, target_len)) }
            .unwrap_or_default()
            .to_owned();
        // SAFETY: same slice contract as above.
        let granted =
            unsafe { std::str::from_utf8(std::slice::from_raw_parts(granted, granted_len)) }
                .unwrap_or_default()
                .to_owned();
        fake.grants
            .lock()
            .expect("grants lock")
            .push((target, granted));
        STATUS_OK
    }

    unsafe extern "C" fn startup_emit(
        host: *mut c_void,
        event: *const u8,
        event_len: usize,
        payload: *const u8,
        payload_len: usize,
    ) -> i32 {
        // SAFETY: the handle aliases the test-owned fake; both slices
        // are valid for this call per the vtable contract.
        let fake = unsafe { &*(host.cast::<StartupHost>()) };
        // SAFETY: same slice contract as above.
        let event = unsafe { std::str::from_utf8(std::slice::from_raw_parts(event, event_len)) }
            .expect("utf-8 event")
            .to_owned();
        // SAFETY: same slice contract as above.
        let payload = unsafe { std::slice::from_raw_parts(payload, payload_len) }.to_vec();
        fake.emits
            .lock()
            .expect("emits lock")
            .push((event, payload));
        STATUS_OK
    }

    unsafe extern "C" fn startup_realm_spawn(
        host: *mut c_void,
        realm: u64,
        _path: *const u8,
        _path_len: usize,
        _config: *const u8,
        _config_len: usize,
        out_buf: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the handle aliases the test-owned fake.
        let fake = unsafe { &*(host.cast::<StartupHost>()) };
        let realm = if realm == 0 {
            fake.next_realm
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        } else {
            realm
        };
        let body = format!(r#"{{"realm":{realm},"child":3,"state":"active"}}"#);
        // SAFETY: the caller-owned buffer contract.
        if unsafe { write_out(body.as_bytes(), out_buf, cap, out_len) } {
            STATUS_OK
        } else {
            dougong_abi::STATUS_CAPACITY
        }
    }

    unsafe extern "C" fn startup_realm_require(
        host: *mut c_void,
        realm: u64,
        service: *const u8,
        service_len: usize,
        method: u32,
        in_data: *const u8,
        in_len: usize,
        out_buf: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the handle aliases the test-owned fake; the slices are
        // valid for this call per the vtable contract.
        let fake = unsafe { &*(host.cast::<StartupHost>()) };
        // SAFETY: same slice contract as above.
        let service =
            unsafe { std::str::from_utf8(std::slice::from_raw_parts(service, service_len)) }
                .expect("utf-8 service")
                .to_owned();
        // SAFETY: same slice contract as above.
        let payload = unsafe { std::slice::from_raw_parts(in_data, in_len) }.to_vec();
        fake.realm_requires
            .lock()
            .expect("realm requires lock")
            .push((realm, service, method, payload));
        let body = if method == METHOD_REALM_ADOPT {
            r#"{"adopted":true}"#
        } else {
            r#"{"sessionId":"s1"}"#
        };
        // SAFETY: the caller-owned buffer contract.
        if unsafe { write_out(body.as_bytes(), out_buf, cap, out_len) } {
            STATUS_OK
        } else {
            dougong_abi::STATUS_CAPACITY
        }
    }

    unsafe extern "C" fn startup_realm_retire(_host: *mut c_void, _child: u64) -> i32 {
        STATUS_OK
    }

    /// Builds the host vtable over the startup fake.
    fn startup_host_exports(fake: &'static StartupHost) -> HostExports {
        HostExports {
            host_handle: std::ptr::from_ref(fake).cast_mut().cast::<c_void>(),
            require: startup_require,
            emit: startup_emit,
            grant: startup_grant,
            dispatch: crate::outbound::noop_dispatch,
            realm_spawn: startup_realm_spawn,
            realm_retire: startup_realm_retire,
            realm_require: startup_realm_require,
            ..fr_wire::vtable::inert_host_exports()
        }
    }

    /// One minimal configured entry (`configured_agents::ConfiguredAgent`
    /// literal with every option set for the payload assertions).
    fn full_entry() -> crate::configured_agents::ConfiguredAgent {
        crate::configured_agents::ConfiguredAgent {
            id: "worker".to_owned(),
            session_id: None,
            provider: Some("deepseek-official".to_owned()),
            model: Some("deepseek-flash".to_owned()),
            reasoning_effort: Some("high".to_owned()),
            max_tokens: Some(8192),
            cwd: Some("/repo".to_owned()),
            resume_session_id: None,
        }
    }

    /// The startup driver drives the create arm over the realm with the
    /// camelCase wire payload and registers the session's realm (spec:
    /// 配置 agent 无 session-id 直建新会话).
    #[test]
    fn configured_startup_drives_the_create_arm_over_the_realm() {
        let fake = Box::leak(Box::new(StartupHost::new()));
        let state = ShellState::new(Outbound::new(startup_host_exports(fake)));
        let driver = super::ParentStartupDriver {
            outbound: state.sessions.outbound,
            shared: &state.shared,
        };
        crate::configured_agents::run_startup(&[full_entry()], &driver);

        let requires = fake
            .realm_requires
            .lock()
            .expect("realm requires lock")
            .clone();
        assert_eq!(
            requires.len(),
            2,
            "handshake then the routed CREATE: {requires:?}"
        );
        assert_eq!(requires[0].2, METHOD_REALM_ADOPT);
        assert_eq!(requires[1].2, METHOD_CREATE);
        let create: serde_json::Value =
            serde_json::from_slice(&requires[1].3).expect("create payload json");
        let session_id = create["sessionId"].as_str().expect("the session id");
        assert!(
            session_id.starts_with("worker-session-"),
            "the fresh combined id shape: {session_id}"
        );
        assert_eq!(create["cwd"], "/repo");
        assert_eq!(create["provider"], "deepseek-official");
        assert_eq!(create["model"], "deepseek-flash");
        assert_eq!(create["reasoningEffort"], "high");
        assert_eq!(create["maxTokens"], 8192);
        assert!(
            state
                .shared
                .realms
                .lock()
                .expect("realm registry lock")
                .contains_key(session_id),
            "the session's realm is registered"
        );
    }

    /// The failure report warns and emits the dsh event verbatim; once
    /// the gate stops (teardown began), reports are suppressed (spec:
    /// 启动失败事件随插件处置抑制).
    #[test]
    fn configured_startup_reports_failures_and_suppresses_them_after_stop() {
        use crate::configured_agents::LifecycleDriver as _;
        let fake = Box::leak(Box::new(StartupHost::new()));
        let state = ShellState::new(Outbound::new(startup_host_exports(fake)));
        let driver = super::ParentStartupDriver {
            outbound: state.sessions.outbound,
            shared: &state.shared,
        };
        let report = crate::configured_agents::FailureReport {
            config_id: "worker".to_owned(),
            action: "restore",
            session_id: "exact-1".to_owned(),
            error: "boom".to_owned(),
        };
        driver.report_failure(&report);
        let emits = fake.emits.lock().expect("emits lock").clone();
        assert_eq!(emits.len(), 1);
        assert_eq!(
            emits[0].0,
            fr_wire::services::events::EVENT_AGENT_LOOP_CONFIG_START_FAILED
        );
        let payload: serde_json::Value = serde_json::from_slice(&emits[0].1).expect("payload json");
        assert_eq!(payload["sessionId"], "exact-1");
        assert_eq!(payload["error"], "boom");

        state.shared.startup.stop();
        driver.report_failure(&report);
        assert_eq!(
            fake.emits.lock().expect("emits lock").len(),
            1,
            "teardown suppresses the late report"
        );
    }

    /// setup spawns the configured-startup thread and teardown joins it
    /// before returning (spec: 启动线程随插件 teardown 汇合).
    #[test]
    fn configured_startup_thread_joins_before_teardown_returns() {
        let fake = Box::leak(Box::new(StartupHost::new()));
        let host = startup_host_exports(fake);
        let config = br#"{"agents":[{"id":"worker","cwd":"/repo"}]}"#;
        // SAFETY: `setup` is the ABI entry the loader calls once per
        // activation; the vtable and config bytes stay alive for the
        // call, and the returned handle is torn down below.
        let handle =
            unsafe { super::setup(std::ptr::from_ref(&host), config.as_ptr(), config.len()) };
        assert!(!handle.is_null(), "setup declines: {config:?}");
        // SAFETY: the handle is the Box pointer `setup` leaked; teardown
        // consumes it exactly once.
        unsafe { super::teardown(handle) };
        let requires = fake
            .realm_requires
            .lock()
            .expect("realm requires lock")
            .clone();
        assert!(
            requires
                .iter()
                .any(|(_, _, method, _)| *method == METHOD_CREATE),
            "the startup thread drove the create arm before the join: {requires:?}"
        );
    }
}
