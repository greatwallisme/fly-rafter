//! The outbound dynamic-channel buffer constants (the growable
//! caller-owned `out` buffer every dylib vtable call starts from).
//!
//! Every `STATUS_CAPACITY` doubling re-invokes the callee, so the
//! initial cap trades memory against repeated callee work. The two
//! values are pinned by measurement, not taste:
//!
//! - [`INITIAL_REPLY_CAPACITY`]: the general default. The known-large
//!   replies (the tool list rides ~58 KiB, the SDK section ~29 KiB)
//!   fit the first attempt at 256 KiB.
//! - [`AGENT_LOOP_INITIAL_REPLY_CAPACITY`]: the agent-loop vtable
//!   face. The 2026-11-08 bisect pinned a host boundary on this face:
//!   the in-process boot (`host_boot`) hangs when the first require
//!   attempts a buffer at or above 64 KiB (32 KiB passes; 64/256 KiB
//!   hang), and replies in the 16-32 KiB range must fit the first
//!   attempt because growth across the boundary hangs too. Both the
//!   `ptc_run` e2e suite and `host_boot` are green only at 32 KiB. The
//!   mechanism sits in the dougong host's vtable require path;
//!   raising this past 32 KiB needs a dougong amendment, not a
//!   fr-side change.

/// The default initial `out` buffer for one outbound vtable call
/// (require/dispatch/emit-shaped faces whose largest known replies are
/// the tool list and the SDK section text).
pub const INITIAL_REPLY_CAPACITY: usize = 256 * 1024;

/// The agent-loop face's initial `out` buffer (the empirical host
/// boundary; see the module docs).
pub const AGENT_LOOP_INITIAL_REPLY_CAPACITY: usize = 32 * 1024;
