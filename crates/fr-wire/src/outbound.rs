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
//! - [`AGENT_LOOP_INITIAL_REPLY_CAPACITY`]: the agent-loop face's initial
//!   cap. The historical 32 KiB value came from a 2026-11-08 bisect of a
//!   host buffer-growth hang; dougong 0.7.3's single-shot provider buffer
//!   and deferred-reply slot removed the re-execution behind that hang,
//!   and a 2026-11-09 real tool run passes with the general 256 KiB cap.
//!   The single-execution guarantee no longer depends on the initial size
//!   (CAPACITY retries are served from the deferred reply).

/// The default initial `out` buffer for one outbound vtable call
/// (require/dispatch/emit-shaped faces whose largest known replies are
/// the tool list and the SDK section text).
pub const INITIAL_REPLY_CAPACITY: usize = 256 * 1024;

/// The agent-loop face's initial `out` buffer (see the module docs).
pub const AGENT_LOOP_INITIAL_REPLY_CAPACITY: usize = 256 * 1024;
