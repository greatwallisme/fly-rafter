// Rust guideline compliant 2026-10-27
//! The C-ABI dylib plugin shell (PRD 4.5): fr-agent-loop's artifact
//! surface over the dougong dynamic channel.
//!
//! Kernel-family edge: this module and [`crate::outbound`] are the only
//! `dougong-abi` consumers; the rest of the crate stays a plain rlib.
//!
//! This is the first fr plugin that retains the ABI v3 outbound vtable:
//! `setup` copies `HostExports` by value into the shell state (callable
//! until `teardown` returns) and loop threads receive [`crate::outbound::Outbound`] copies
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

pub use crate::agent_service::{
    METHOD_CANCEL, METHOD_CREATE, METHOD_CREATE_FROM_DATA, METHOD_DESCRIBE, METHOD_DISPOSE,
    METHOD_FOLD, METHOD_FOLD_INBOX, METHOD_FOLLOWUP, METHOD_INBOX_CLEAR, METHOD_INBOX_MUTATE,
    METHOD_INBOX_PREPEND, METHOD_INJECT, METHOD_LIST, METHOD_LIVE, METHOD_LIVE_SET,
    METHOD_MAINTENANCE_BEGIN, METHOD_MAINTENANCE_END, METHOD_MAINTENANCE_POLL,
    METHOD_PROMPT_VARIABLE_MODEL, METHOD_PROMPT_VARIABLE_PROVIDER, METHOD_REALM_ADOPT,
    METHOD_RESUME, METHOD_SEND, METHOD_SET_OPTIONS, METHOD_STATUS, METHOD_STEER, METHOD_VIEW_INBOX,
    SERVICE_NAME,
};

use dougong_abi::ABI_VERSION;
pub use fr_wire::event::CancelCause;

mod mailbox;
pub use mailbox::{
    InboundCommand, RetryWait, RouteFacts, RouteSelection, SessionMailbox, SessionMap,
    session_mailbox,
};
mod archive_admission;
pub use archive_admission::{
    EV_ARCHIVE_ACTIVITY, EV_ARCHIVE_STOP, EVENT_SESSION_ACTIVITY, EVENT_SESSION_STOP,
};
mod state;
use state::{
    CancelRequest, CreateRequest, InboxMutateRequest, LiveSetRequest, MessageRequest,
    PrependRequest, ResumeRequest, SendRequest, SessionRequest, SetOptionsRequest, Shared,
    StatusRequest, WindowRequest,
};
pub use state::{InboxMutateAction, ShellState};
mod dispatch;
use dispatch::parse;
pub use dispatch::{dispatch, handle_chunk_ready, handle_tools_settled};
mod lifecycle;
use lifecycle::{
    dispatch_lifecycle, dispatch_routed, dispose_session_record, is_realm_child_config,
};
mod activation;
pub use activation::{
    EV_CHUNK_READY, EV_TOOLS_SETTLED, EVENT_CHUNK_READY, EVENT_TOOLS_SETTLED, PLUGIN_NAME,
};
use activation::{call, descriptor, on_event, on_next, plugin_name, setup, teardown};

#[cfg(test)]
use activation::{DESCRIPTOR, deprecated_agents_warns, shutdown_and_join};
#[cfg(test)]
use lifecycle::{
    LifecycleArm, REALM_CHILD_CONFIG, current_role, parent_lifecycle_arm, realm_adopt_handshake,
};

mod export;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod archive_tests;
