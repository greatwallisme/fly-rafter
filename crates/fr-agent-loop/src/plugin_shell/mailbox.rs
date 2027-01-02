use super::{CancelCause, InboxMutateAction};
use crate::driver::AgentOptions;
use crate::inbox::InboxTarget;
use crate::outbound::Outbound;
use fr_wire::message::Message;
use std::collections::HashMap;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::Condvar;
use std::sync::Mutex;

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
    /// Clears every pending inbox occurrence (the dsh `agent.inbox.clear()`
    /// carrier the subagent fork step uses).
    ClearInbox,
    /// Prepends one input at the head of an inbox queue (the dsh
    /// `agent.inbox.prepend` closure face). `wakeup` starts a turn when the
    /// loop is idle (fr extension for the asynchronous restore path; default
    /// false); an id already pending in either queue is skipped.
    PrependInput {
        /// Which inbox queue the input targets.
        target: InboxTarget,
        /// The queued user message.
        message: Message,
        /// Whether the entry wakes an idle driver.
        wakeup: bool,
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
    pub(super) outbound: Outbound,
    /// The loop's status snapshot the query face reads (decision 46); the
    /// driver's phase machine commits through this same shared cell, so
    /// the query face and the driver can never disagree.
    pub(super) status: std::sync::Arc<crate::phase::StatusCell>,
    /// The inbox's pending-message count the query face folds: a message
    /// spliced into the inbox still awaits a turn boundary's claim, so the
    /// query answers Running until the loop claims it (the
    /// settlement-notice closing-message window — the driver draining the
    /// command clears the mailbox half of the fence before the claim).
    pub(super) pending_inbox: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// Whether a cancel command is queued but not yet applied by the driver.
    /// Long synchronous listeners (automatic compaction) poll this through
    /// the status face; the driver clears it when it applies the cancel.
    pub(super) cancel_pending: std::sync::atomic::AtomicBool,
    /// The declared agent route (dsh `AgentOptions.provider`/`.model`,
    /// fixed at construction): the query face's additive route fields
    /// (the 17f Q1 ruling). Re-created by a live `SET_OPTIONS` call.
    pub(super) route: Mutex<Option<RouteFacts>>,
    /// The declared agent options for future turns (the M3 ACP
    /// `SET_OPTIONS` face); the driver reads this per request.
    pub(super) declared: Mutex<AgentOptions>,
    /// The current turn's pinned selection (the M3 ACP follow-up
    /// selection carrier): `(turn, options)` overrides `declared` while
    /// that exact turn runs.
    pub(super) turn_selection: Mutex<Option<(u64, AgentOptions)>>,
    /// Admitted-but-unclaimed message selections, keyed by message id
    /// (pinned at claim, released at turn end).
    pub(super) pending_selections: Mutex<HashMap<String, AgentOptions>>,
    /// The remote maintenance window (the wire face of dsh
    /// `runMaintenance`): the shell's begin/poll/end faces and the
    /// driver's cancel arm share this one marker, and the driver mirrors
    /// it into its phase machine at its park points.
    pub(super) window: Mutex<Option<WindowState>>,
    /// The transition mutex: the serialization domain shared by
    /// `maintenance_begin` (busy check + window insert) and the driver's
    /// idle-to-running commit (window mirror + phase commit). Holding it
    /// across both halves is what makes the admission atomic — without
    /// it, a turn starting between the status read and the window insert
    /// would run beside an open window and both sides would pass their
    /// checks (the dsh busy contract would break). Lock order: this
    /// mutex is always the outermost lock; `window` and `inner` may be
    /// taken while it is held, never the reverse.
    pub(super) transition: Mutex<()>,
    pub(super) inner: Mutex<MailboxInner>,
    pub(super) wake: Condvar,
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

/// One live model-selection update.
///
/// The M3 ACP `SET_OPTIONS` face and the follow-up selection carrier:
/// present route fields replace the declared ones and absent route fields
/// stay; the effort is exactly what the update names — absent means the
/// provider default (see [`SessionMailbox::apply_selection`]).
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
pub(super) struct WindowState {
    pub(super) token: String,
    pub(super) aborted: bool,
}

#[derive(Debug)]
pub(super) struct MailboxInner {
    pub(super) commands: VecDeque<InboundCommand>,
    /// Commands popped but whose durable application has not finished
    /// (the driver's one-at-a-time application). The status query face
    /// folds this into Running: wholesale draining before applying left
    /// a window where scheduled work was invisible to the whenIdle
    /// fence — the runner then tore the agent down under a queued
    /// settlement-notice turn (the `acp_delegate` closing-message race).
    pub(super) applying: usize,
    /// The one-bit pending wake (Q84-B2): a signal that "a data source
    /// the driver polls has new facts", never a fact cache. Producers
    /// set it; `wait_step` consumes it one-shot, so a stale wake costs
    /// exactly one extra poll of the authoritative sources and never a
    /// busy loop.
    pub(super) pending_wake: bool,
    pub(super) shutdown: bool,
}

impl SessionMailbox {
    pub(super) fn new(outbound: Outbound) -> Self {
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
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let mut route = self
            .route
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        self.route
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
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
            .unwrap_or_else(std::sync::PoisonError::into_inner) = options;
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
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// The options one turn's requests assemble under (the dsh
    /// `selection.current` read).
    ///
    /// The selection pinned for that exact turn wins while it runs, else
    /// the live declared options apply. The driver snapshots this once per
    /// step so the admitted notice and the request config can never
    /// disagree.
    ///
    /// # Panics
    ///
    /// Panics if a shared lock is poisoned (a holder panicked).
    #[must_use]
    pub fn effective_options(&self, turn: u64) -> AgentOptions {
        self.pinned_selection(turn)
            .unwrap_or_else(|| self.declared_options())
    }

    /// Applies one live `SET_OPTIONS` selection — the dsh pick rule.
    ///
    /// Present route fields replace the declared ones and absent route
    /// fields stay (the dsh `set_config_option` single-field mutation).
    /// The effort is exactly what the pick names: a pick carrying an
    /// effort installs it, and a pick without one runs the route at the
    /// provider default — the previous effort never outlives the pick
    /// that set it, whether or not the route changed (`selectModel` builds
    /// `selected` from `resolveCallConfig({provider, model, ...effort?})`
    /// and `installModelSelection` drops the inherited effort before
    /// re-adding only `selected.reasoningEffort`). The logged Change
    /// header then matches a `{provider, model}` pick, so the
    /// `modelSelection` pending slot retires. The query route facts
    /// follow.
    ///
    /// # Panics
    ///
    /// Panics if a shared lock is poisoned (a holder panicked).
    pub fn apply_selection(&self, selection: &RouteSelection) {
        let mut options = self
            .declared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(provider) = &selection.provider {
            options.provider = Some(provider.clone());
        }
        if let Some(model) = &selection.model {
            options.model = Some(model.clone());
        }
        selection
            .reasoning_effort
            .clone_into(&mut options.reasoning_effort);
        let mut route = self
            .route
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
            .unwrap_or_else(std::sync::PoisonError::into_inner)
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
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((turn, selection));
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
            .unwrap_or_else(std::sync::PoisonError::into_inner)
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
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let _transition = self
            .transition
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.status() == crate::phase::AgentStatus::Running {
            return Err(format!("agent \"{session_id}\" already has active work"));
        }
        let mut window = self
            .window
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let window = self
            .window
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let mut window = self
            .window
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        self.window
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some()
    }

    /// Arms the window's abort flag (the driver's cancel arm; the dsh
    /// signal's mid-flight face — the remote job's poll observes it).
    ///
    /// # Panics
    ///
    /// Panics if a shared lock is poisoned (a holder panicked).
    pub fn mark_window_aborted(&self) {
        if let Some(state) = self
            .window
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_mut()
        {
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
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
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
    pub(super) fn notify_wake(&self) {
        {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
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
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let _transition = self
            .transition
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        step()
    }

    /// Reports whether shutdown was requested.
    ///
    /// # Panics
    ///
    /// Panics if the mailbox lock is poisoned (a holder panicked).
    pub fn is_shutdown(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .shutdown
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
    pub(super) outbound: Outbound,
    pub(super) sessions: Mutex<HashMap<String, Arc<SessionMailbox>>>,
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
        let sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
    let mut sessions = map
        .sessions
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mailbox = Arc::clone(
        sessions
            .entry(session_id.to_owned())
            .or_insert_with(|| Arc::new(SessionMailbox::new(map.outbound))),
    );
    drop(sessions);
    mailbox
}
