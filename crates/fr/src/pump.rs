//! The host event pump (事件泵).
//!
//! The kernel's event queue is the dispatch machinery (fixed worker pool,
//! per-event-name FIFO); the pump face adds the host-owned relay duty
//! fr-session's Q43-A drain lane documents: the pump drains the outbound
//! mirror lane and re-emits each record onto the kernel bus as
//! `session/*` events, payload verbatim. Plugin-to-plugin delivery rides
//! the kernel dispatch (descriptor listen tables) with no host
//! involvement; the pump's own duty is the fr-session drain relay
//! (fr-session service.rs:30-33 contract).
//!
//! The relay runs on its own kernel-lane thread: a blocking drive there
//! parks only the lane, while the runtime thread keeps the tokio driver
//! alive (the dougong `runtime_starvation` contract refuses kernel calls
//! from the runtime thread of a current-thread runtime). The tick is the
//! documented advisory cadence (Q43-A): kernel events wake the loop side,
//! not the pump.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use dougong::{Context, Invoker};

use crate::lane::drive_on_lane;

/// The pump tick: the drain cadence. The lane is advisory (fr-session
/// Q43-A), so a bounded tick trades latency for a quiescent idle loop; the
/// agent loop's own notifications wake the loop side, not the pump.
const PUMP_TICK: Duration = Duration::from_millis(50);

/// The pump lane's stop flag: shutdown flips it and joins the thread.
#[derive(Clone, Debug, Default)]
pub struct PumpStop(Arc<AtomicBool>);

impl PumpStop {
    /// Flips the stop flag; the lane exits after its current tick.
    pub fn stop(&self) {
        self.0.store(true, Ordering::Release);
    }

    /// Whether the lane observed the stop.
    #[must_use]
    pub fn stopped(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// Spawns the pump relay on its own kernel-lane thread.
///
/// # Panics
///
/// Panics only if the lane thread cannot spawn (thread-exhaustion level
/// failure; nothing the boot can recover).
#[must_use]
pub fn spawn(rt: tokio::runtime::Handle, ctx: Context) -> (std::thread::JoinHandle<()>, PumpStop) {
    let stop = PumpStop::default();
    let lane_stop = stop.clone();
    let handle = std::thread::Builder::new()
        .name("fr-pump-lane".to_owned())
        .spawn(move || {
            let _lane = dougong_dylib::enter_kernel_lane();
            while !lane_stop.stopped() {
                std::thread::sleep(PUMP_TICK);
                for (name, payload) in drain_records(&rt, &ctx) {
                    // Re-emit verbatim: the record payload crosses
                    // unchanged (the fr-session Q43-A contract names the
                    // pump as the relay).
                    ctx.emit(&name, payload);
                }
            }
        })
        .expect("the pump lane spawns");
    (handle, stop)
}

/// The final drain at shutdown.
///
/// The mirror lane's remaining records are dispatched with `serial`, which
/// awaits every listener; a fire-and-forget tick can lose the last
/// turn/end or disposed edge to process exit, and the projection cache's
/// durable checkpoint must observe it (REQ-FR-SESSION-23). The drain runs
/// synchronously on the caller's kernel-lane thread (the shutdown sequence
/// is lane-resident).
pub fn final_drain(rt: &tokio::runtime::Handle, ctx: &Context) {
    for (name, payload) in drain_records(rt, ctx) {
        drop(ctx.serial(&name, payload));
    }
}

/// Drains the session mirror lane into `(event name, payload)` pairs (the
/// mirror-lane read rides a lane-sanctioned blocking drive).
fn drain_records(rt: &tokio::runtime::Handle, ctx: &Context) -> Vec<(String, serde_json::Value)> {
    let Ok(invoker) = ctx.require::<Invoker>("session-persistence") else {
        return Vec::new();
    };
    let Ok(reply) = drive_on_lane(rt, invoker.call(8, b"{}".to_vec())) else {
        return Vec::new();
    };
    let Ok(envelopes) = serde_json::from_slice::<serde_json::Value>(&reply) else {
        return Vec::new();
    };
    envelopes
        .get("records")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|record| {
            let kind = record.get("kind").and_then(serde_json::Value::as_str)?;
            Some((
                format!("session/{kind}"),
                record
                    .get("payload")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null),
            ))
        })
        .collect()
}
