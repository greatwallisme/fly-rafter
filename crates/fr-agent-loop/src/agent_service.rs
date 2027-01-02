//! The `'agent'` service face constants.
//!
//! Shell-free so dependent plugin artifacts can share the selectors
//! without pulling this crate's FFI export object into their link (the
//! rlib-pulls-by-object judgment, batch 2a).

/// The provided service name consumers call.
pub const SERVICE_NAME: &str = "agent";

/// Method selector: queue one input with full target and wake control
/// (`{sessionId, message, target, wakeup}`; dsh `send`).
pub const METHOD_SEND: u32 = 0;

/// Method selector: queue one steering input (`{sessionId, message}`;
/// target next-step, wakes the driver; dsh `steer`).
pub const METHOD_STEER: u32 = 1;

/// Method selector: queue one non-waking injection (`{sessionId,
/// message}`; target next-step, no wake; dsh `inject`).
pub const METHOD_INJECT: u32 = 2;

/// Method selector: queue one follow-up input (`{sessionId, message}`;
/// target next-turn, wakes the driver; dsh `followup`).
pub const METHOD_FOLLOWUP: u32 = 3;

/// Method selector: request cancellation (`{sessionId, cause,
/// keepInbox?}`; dsh `cancel`).
pub const METHOD_CANCEL: u32 = 4;

/// Method selector: shell metadata echo (`{}`).
pub const METHOD_DESCRIBE: u32 = 5;

/// Method selector: query the session's loop status
/// (`{sessionId}` → `{status, provider?, model?}` — the additive route
/// fields are the dsh summarizer's `agent.options` fallback).
pub const METHOD_STATUS: u32 = 6;

/// Method selector: open the remote maintenance window
/// (`{sessionId}` → `{token}`; the dsh `runMaintenance` busy check and
/// phase admission).
///
/// The window splits across three faces because the dsh job closure
/// cannot cross the wire and a callback endpoint would re-enter the
/// caller's instance.
pub const METHOD_MAINTENANCE_BEGIN: u32 = 7;

/// Method selector: read the window's abort flag
/// (`{sessionId, token}` → `{aborted}`; the dsh job's `AbortSignal`).
pub const METHOD_MAINTENANCE_POLL: u32 = 8;

/// Method selector: close the window and converge
/// (`{sessionId, token}` → `{}`; the dsh `finally` idle commit plus the
/// wake replay).
pub const METHOD_MAINTENANCE_END: u32 = 9;

/// Method selector: create the session and spawn its driver thread
/// (`{sessionId, cwd, provider?, model?, reasoningEffort?, maxTokens?}`
/// → `{sessionId}`; the dsh `agents.create`; Q9A route projection).
pub const METHOD_CREATE: u32 = 10;

/// Method selector: create a session from supplied data (the dsh
/// `agents.createFromData`; accepts seed/inheritedEventCount/meta and
/// rejects `mode: "restore"` with `AGENT_INVALID_OPTIONS`).
pub const METHOD_CREATE_FROM_DATA: u32 = 23;

/// Method selector: adopt one persisted session and spawn its driver
/// over the restored log (the dsh `agents.resume`).
///
/// `{sessionId, provider?, model?, reasoningEffort?, maxTokens?}` →
/// `{sessionId}`; Q9A route projection.
pub const METHOD_RESUME: u32 = 11;

/// Method selector: liveness probe (`{sessionId}` → `{live}`); never
/// creates the session mailbox (the dsh `agents.get` liveness read).
pub const METHOD_LIVE: u32 = 12;

/// Method selector: the live Agent session ids (`{}` → `{sessionIds}`; the
/// dsh `agents.list()` read).
pub const METHOD_LIST: u32 = 26;

/// Method selector: realm-spawned child handshake (`{"role":"child"}` →
/// `{adopted: true}`).
///
/// The parent calls it on its realm-spawned child before routing the
/// session lifecycle into the realm; the first ADOPT adopts the `Child`
/// role on a role-less activation (the 18e `fiber_realm` ruling).
pub const METHOD_REALM_ADOPT: u32 = 13;

/// Method selector: apply one live selection to future turns
/// (`{sessionId, provider?, model?, reasoningEffort?}` → `{}`; the M3 ACP
/// `session/set_config_option`).
pub const METHOD_SET_OPTIONS: u32 = 14;

/// Method selector: dispose one live session scope (`{sessionId}` →
/// `{}`; the parent retires the session realm, a child joins its local
/// driver; the M3 ACP `session/close`).
pub const METHOD_DISPOSE: u32 = 15;

/// Method selector: the relay's fold-call face for `turnBoundary`
/// (`{header, inheritedEventCount, events, seed, fromSeq}` → `{state}`).
///
/// Pure, no outbound requires; the 2026-11-12 projection-registration
/// wiring.
pub const METHOD_FOLD: u32 = 16;

/// Method selector: the relay's fold-call face for `inbox`.
///
/// The same wire contract as `METHOD_FOLD`; one endpoint per
/// registration because the request names no key.
pub const METHOD_FOLD_INBOX: u32 = 17;

/// Method selector: the batch liveness read (`{sessionIds: [string]}` →
/// `{live: {sessionId: bool}}`).
///
/// One round trip replaces a probe per header for consumers that filter a
/// whole stored-header list; each id follows the `METHOD_LIVE` rule and
/// never creates a mailbox.
pub const METHOD_LIVE_SET: u32 = 18;

/// Method selector: mutate one still-pending inbox occurrence
/// (`{sessionId, itemId, action}` → `{accepted, found}`; the dsh
/// `agent.inbox.replace` / `remove` / `steer` closure face).
///
/// The action wire shape is `{kind:'edit', content:[TextBlock]}`,
/// `{kind:'remove'}`, or `{kind:'steer'}`. The shell consults the folded
/// `inbox` projection to answer `found` honestly (an id no longer pending
/// never enqueues a mutation), then enqueues the durable splice the loop
/// thread commits — exactly the `steer`/`followup` path.
pub const METHOD_INBOX_MUTATE: u32 = 19;

/// Method selector: clear every pending inbox occurrence for one live agent.
///
/// `{sessionId}` → `{cleared:true}`; the dsh `agent.inbox.clear()` carrier
/// the subagent fork step uses so inherited queued input is not processed.
pub const METHOD_INBOX_CLEAR: u32 = 27;

/// Method selector: the `{{provider}}` prompt-variable provider endpoint
/// (dsh agent-loop init: `context.modelSelection?.provider ??
/// context.agent?.options.provider`).
pub const METHOD_PROMPT_VARIABLE_PROVIDER: u32 = 24;

/// Method selector: the `{{model}}` prompt-variable provider endpoint.
pub const METHOD_PROMPT_VARIABLE_MODEL: u32 = 25;

/// Method selector: the `inbox` projection's wire view (`{state}` →
/// `{value}`).
///
/// dsh declares `view: state => state` for `inbox`, so the wire value is
/// the fold state itself; the endpoint exists so the relay never calls
/// back into this activation (an owner → relay → owner instance-lock
/// cycle is a `reentrancy_cycle`). `turnBoundary` declares no wire at all
/// in dsh, so it registers without one and no delivery edge serves it.
pub const METHOD_VIEW_INBOX: u32 = 20;

/// Method selector: prepend one message at the head of the next-step inbox
/// (`{sessionId, message}` → `{queued:true}`; the dsh
/// `agent.inbox.prepend('next-step', message)` carrier).
pub const METHOD_INBOX_PREPEND: u32 = 28;

#[cfg(test)]
mod tests {
    /// The local face pins the shared protocol table selector-for-selector
    /// (the batch-2a placement judgment: dependent artifacts share the
    /// constants through fr-wire; the owner pins its own spellings).
    #[test]
    fn face_matches_the_shared_protocol_table() {
        use super::{
            METHOD_CANCEL, METHOD_CREATE, METHOD_CREATE_FROM_DATA, METHOD_DESCRIBE, METHOD_DISPOSE,
            METHOD_FOLD, METHOD_FOLD_INBOX, METHOD_FOLLOWUP, METHOD_INBOX_CLEAR,
            METHOD_INBOX_MUTATE, METHOD_INBOX_PREPEND, METHOD_INJECT, METHOD_LIST, METHOD_LIVE,
            METHOD_LIVE_SET, METHOD_MAINTENANCE_BEGIN, METHOD_MAINTENANCE_END,
            METHOD_MAINTENANCE_POLL, METHOD_PROMPT_VARIABLE_MODEL, METHOD_PROMPT_VARIABLE_PROVIDER,
            METHOD_REALM_ADOPT, METHOD_RESUME, METHOD_SEND, METHOD_SET_OPTIONS, METHOD_STATUS,
            METHOD_STEER, SERVICE_NAME,
        };
        use fr_wire::services::agent::{
            METHOD_CANCEL as W_CANCEL, METHOD_CREATE as W_CREATE,
            METHOD_CREATE_FROM_DATA as W_CREATE_FROM_DATA, METHOD_DESCRIBE as W_DESCRIBE,
            METHOD_DISPOSE as W_DISPOSE, METHOD_FOLD as W_FOLD, METHOD_FOLD_INBOX as W_FOLD_INBOX,
            METHOD_FOLLOWUP as W_FOLLOWUP, METHOD_INBOX_CLEAR as W_INBOX_CLEAR,
            METHOD_INBOX_MUTATE as W_INBOX_MUTATE, METHOD_INBOX_PREPEND as W_INBOX_PREPEND,
            METHOD_INJECT as W_INJECT, METHOD_LIST as W_LIST, METHOD_LIVE as W_LIVE,
            METHOD_LIVE_SET as W_LIVE_SET, METHOD_MAINTENANCE_BEGIN as W_BEGIN,
            METHOD_MAINTENANCE_END as W_END, METHOD_MAINTENANCE_POLL as W_POLL,
            METHOD_PROMPT_VARIABLE_MODEL as W_PROMPT_VARIABLE_MODEL,
            METHOD_PROMPT_VARIABLE_PROVIDER as W_PROMPT_VARIABLE_PROVIDER,
            METHOD_REALM_ADOPT as W_REALM_ADOPT, METHOD_RESUME as W_RESUME, METHOD_SEND as W_SEND,
            METHOD_SET_OPTIONS as W_SET_OPTIONS, METHOD_STATUS as W_STATUS,
            METHOD_STEER as W_STEER, SERVICE_NAME as W_SERVICE,
        };
        assert_eq!(SERVICE_NAME, W_SERVICE);
        assert_eq!(METHOD_SEND, W_SEND);
        assert_eq!(METHOD_STEER, W_STEER);
        assert_eq!(METHOD_INJECT, W_INJECT);
        assert_eq!(METHOD_FOLLOWUP, W_FOLLOWUP);
        assert_eq!(METHOD_CANCEL, W_CANCEL);
        assert_eq!(METHOD_DESCRIBE, W_DESCRIBE);
        assert_eq!(METHOD_STATUS, W_STATUS);
        assert_eq!(METHOD_MAINTENANCE_BEGIN, W_BEGIN);
        assert_eq!(METHOD_MAINTENANCE_POLL, W_POLL);
        assert_eq!(METHOD_MAINTENANCE_END, W_END);
        assert_eq!(METHOD_CREATE, W_CREATE);
        assert_eq!(METHOD_CREATE_FROM_DATA, W_CREATE_FROM_DATA);
        assert_eq!(METHOD_RESUME, W_RESUME);
        assert_eq!(METHOD_LIVE, W_LIVE);
        assert_eq!(METHOD_LIVE_SET, W_LIVE_SET);
        assert_eq!(METHOD_LIST, W_LIST);
        assert_eq!(METHOD_INBOX_MUTATE, W_INBOX_MUTATE);
        assert_eq!(METHOD_INBOX_CLEAR, W_INBOX_CLEAR);
        assert_eq!(METHOD_INBOX_PREPEND, W_INBOX_PREPEND);
        assert_eq!(METHOD_PROMPT_VARIABLE_PROVIDER, W_PROMPT_VARIABLE_PROVIDER);
        assert_eq!(METHOD_PROMPT_VARIABLE_MODEL, W_PROMPT_VARIABLE_MODEL);
        assert_eq!(METHOD_REALM_ADOPT, W_REALM_ADOPT);
        assert_eq!(METHOD_SET_OPTIONS, W_SET_OPTIONS);
        assert_eq!(METHOD_DISPOSE, W_DISPOSE);
        assert_eq!(METHOD_FOLD, W_FOLD);
        assert_eq!(METHOD_FOLD_INBOX, W_FOLD_INBOX);
    }
}

// Rust guideline compliant 2026-10-29
