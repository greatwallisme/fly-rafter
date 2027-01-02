use super::{CancelCause, RouteSelection, SessionMap};
use crate::inbox::InboxTarget;
use crate::outbound::Outbound;
use crate::realm_parent::Role;
use fr_wire::message::Message;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;

/// `send` payload: full control over target and wake (dsh `send`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SendRequest {
    pub(super) session_id: String,
    pub(super) message: Message,
    pub(super) target: InboxTarget,
    pub(super) wakeup: bool,
}

/// `steer` / `inject` / `followup` payload: the entry fixes target and
/// wake (dsh: steer = next-step + wake, inject = next-step + no wake,
/// followup = next-turn + wake).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MessageRequest {
    pub(super) session_id: String,
    pub(super) message: Message,
    /// The pinned selection admitted with this message (the M3 ACP
    /// follow-up carrier); absent for ordinary queueing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) selection: Option<RouteSelection>,
}

/// `inbox-prepend` payload: the dsh `agent.inbox.prepend('next-step', …)`
/// face plus the fr `wakeup` extension (the restore path is asynchronous,
/// so the caller may ask the loop to start a turn when it is idle).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PrependRequest {
    pub(super) session_id: String,
    pub(super) message: Message,
    #[serde(default)]
    pub(super) wakeup: bool,
}

/// `cancel` payload (dsh `cancel(cause, { keepInbox })`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CancelRequest {
    pub(super) session_id: String,
    pub(super) cause: CancelCause,
    #[serde(default)]
    pub(super) keep_inbox: bool,
}

/// `status` payload (the decision-46 query face).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct StatusRequest {
    pub(super) session_id: String,
}

/// `set-options` payload (the M3 ACP live model-control face): the
/// selection fields replace the declared values they name.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SetOptionsRequest {
    pub(super) session_id: String,
    #[serde(flatten)]
    pub(super) selection: RouteSelection,
}

/// `maintenance-begin` payload (the remote job's window admission).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SessionRequest {
    pub(super) session_id: String,
}

/// `live-set` payload: the batch liveness candidacy list.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LiveSetRequest {
    pub(super) session_ids: Vec<String>,
}

/// `maintenance-poll` / `maintenance-end` payload: the window's
/// capability token echo.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WindowRequest {
    pub(super) session_id: String,
    pub(super) token: String,
}

/// `inbox-mutate` payload: one queued occurrence and the requested
/// mutation (the dsh `agent.inbox.replace` / `remove` / `steer` closure
/// face projected onto the wire).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct InboxMutateRequest {
    pub(super) session_id: String,
    pub(super) item_id: fr_wire::ids::MessageId,
    pub(super) action: InboxMutateAction,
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
pub(super) struct CreateRequest {
    pub(super) session_id: String,
    pub(super) cwd: String,
    #[serde(default)]
    pub(super) meta: Option<serde_json::Value>,
    #[serde(default)]
    pub(super) seed: Option<Vec<serde_json::Value>>,
    #[serde(default)]
    pub(super) inherited_event_count: Option<u64>,
    #[serde(default)]
    pub(super) mode: Option<String>,
    pub(super) provider: Option<String>,
    pub(super) model: Option<String>,
    pub(super) reasoning_effort: Option<fr_wire::ReasoningEffortId>,
    pub(super) max_tokens: Option<u64>,
}

/// `resume` payload (the dsh `agents.resume` wire projection; the route
/// fields are the Q9A ruling — the four dsh `agentOptions` fields).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ResumeRequest {
    pub(super) session_id: String,
    pub(super) provider: Option<String>,
    pub(super) model: Option<String>,
    pub(super) reasoning_effort: Option<fr_wire::ReasoningEffortId>,
    pub(super) max_tokens: Option<u64>,
    /// Whether the route fields restore the Session's recorded model
    /// selection (the dsh `AgentModel.current()` value), making them
    /// authoritative instead of a resume-named route that continues the
    /// logged request header's explicit effort.
    #[serde(default)]
    pub(super) selection_recorded: bool,
    /// Whether the caller already resumed the session in persistence and
    /// applied its setup (the pre-publish permission preset window); the
    /// arm attaches the driver without a second `session-resume`.
    #[serde(default)]
    pub(super) preopened: bool,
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
    pub(super) sessions: SessionMap,
    /// Loop-thread handles by session id; `teardown` joins every entry
    /// before the state (and with it the vtable) is released. A parent
    /// activation never spawns loop threads — its children hold their
    /// own registries — so this map stays empty at the parent.
    pub(super) drivers: Mutex<HashMap<String, std::thread::JoinHandle<()>>>,
    /// The registry pair shared across the activation's call entries: the
    /// `Arc` keeps the sharing free of `&mut ShellState` aliasing.
    pub(super) shared: Arc<Shared>,
    /// The preset-mount threads' handles (the teardown discipline: every
    /// plugin-owned thread joins before `teardown` returns — the mount
    /// thread holds an Outbound vtable copy, so a require firing after
    /// teardown is the documented UB window this registry closes).
    pub(super) mount_handles: Mutex<Vec<std::thread::JoinHandle<()>>>,
    /// The shutdown latch the mount threads watch (join needs the thread
    /// to finish; a stuck require cannot be interrupted, so the latch
    /// only marks a post-shutdown mount as skipped).
    pub(super) mount_shutdown: Arc<std::sync::atomic::AtomicBool>,
    /// The realm-retire worker handles (the ABI v6 join discipline):
    /// `realm_retire` must originate on a plugin-owned thread and must
    /// never be joined from inside the dispose foreign entry while this
    /// activation lock is held; `teardown` joins every worker before the
    /// vtable is released.
    pub(super) retire_handles: Mutex<Vec<std::thread::JoinHandle<()>>>,
    /// The turn family's activity computed for the in-flight
    /// `workspace/session-activity` waterfall continuation.
    pub(super) archive_pending: Mutex<Option<Vec<serde_json::Value>>>,
}

/// The registry pair behind [`ShellState::shared`].
#[derive(Debug)]
pub(super) struct Shared {
    /// The activation role (the 18e `fiber_realm` ruling): `Undefined`
    /// until the first role-defining call adopts `Parent` (CREATE/RESUME)
    /// or `Child` (the realm-spawn handshake).
    pub(super) role: Mutex<Role>,
    /// The parent-side registry of spawned session realms: session id to
    /// the (realm label, child handle) pair. The realm label routes the
    /// session methods; the child handle settles the failure cleanup.
    pub(super) realms: Mutex<HashMap<String, (u64, u64)>>,
}

impl ShellState {
    /// Assembles one fresh, role-less activation over the copied vtable.
    pub(super) fn new(outbound: Outbound) -> Self {
        Self {
            sessions: SessionMap::new(outbound),
            drivers: Mutex::new(HashMap::new()),
            shared: Arc::new(Shared {
                role: Mutex::new(Role::Undefined),
                realms: Mutex::new(HashMap::new()),
            }),
            mount_handles: Mutex::new(Vec::new()),
            mount_shutdown: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            retire_handles: Mutex::new(Vec::new()),
            archive_pending: Mutex::new(None),
        }
    }
}
