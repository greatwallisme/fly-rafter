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
                relay(&rt, &ctx, drain_records(&rt, &ctx));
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

/// Relays drained records onto the kernel bus from the calling thread.
///
/// The emit leg enters the captured runtime: the kernel event queue spawns
/// its workers lazily via `tokio::spawn` on the first matched enqueue, and
/// a lane thread carries no reactor of its own. The tick that wins that
/// first-enqueue race on a bare thread otherwise panics mid-run (the
/// 2026-11-12 `fr-pump-lane` panic) and the relay dies; entering the
/// runtime is the kernel's own bridge pattern (`emit_impl` in
/// dougong-dylib).
fn relay(rt: &tokio::runtime::Handle, ctx: &Context, records: Vec<(String, serde_json::Value)>) {
    let _runtime = rt.enter();
    for (name, payload) in records {
        // Re-emit verbatim: the record payload crosses unchanged (the
        // fr-session Q43-A contract names the pump as the relay).
        ctx.emit(&name, payload);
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::mpsc;
    use std::time::Duration;

    use dougong::{BoxFuture, Listener, Next};

    use super::relay;

    /// The relay is the pump lane's emit leg: a lane thread carries no tokio
    /// reactor of its own, and the kernel event queue spawns its workers
    /// lazily on the first matched enqueue. A plain thread relaying into a
    /// virgin dispatcher must deliver instead of panicking (the
    /// 2026-11-12 `fr-pump-lane` mid-run panic).
    #[test]
    fn relay_delivers_on_a_thread_without_a_runtime_context() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("the test runtime builds");
        let ctx = dougong::Context::new();
        let (tx, rx) = mpsc::channel();
        let listener: Listener = Arc::new(move |_ctx, _value: serde_json::Value, _next: Next| {
            let tx = tx.clone();
            Box::pin(async move {
                let _ = tx.send(());
                Ok(serde_json::Value::Null)
            }) as BoxFuture<dougong::Result<serde_json::Value>>
        });
        let _guard = rt
            .block_on(ctx.on("session/created", listener))
            .expect("the probe listener registers");
        let handle = rt.handle().clone();
        let relay_ctx = ctx;
        std::thread::spawn(move || {
            relay(
                &handle,
                &relay_ctx,
                vec![(
                    "session/created".to_owned(),
                    serde_json::json!({"probe": true}),
                )],
            );
        })
        .join()
        .expect("the relay thread survives without a caller-side reactor");
        rx.recv_timeout(Duration::from_secs(5))
            .expect("the relayed record reaches the listener");
    }
}
