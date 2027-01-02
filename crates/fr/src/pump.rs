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

/// `session-persistence` method 8: the outbound mirror drain
/// (`fr_session::service::METHOD_SESSION_DRAIN`). The host binary links no
/// plugin crate, so the selector is pinned here by value; the provider's
/// own test pins it against `fr_wire::services::session_persistence`.
const METHOD_SESSION_DRAIN: u32 = 8;

/// The full durable event mirror (consumed by the transcript/TUI face); the
/// targeted metadata faces are built per event kind by [`session_event_routes`].
const EVENT_SESSION: &str = "session/event";
const EVENT_SESSION_COUNT: &str = "session/event-count";
const EVENT_SESSION_PROJECTION: &str = "session/event-projection";
const EVENT_SESSION_TITLE: &str = "session/event-title";
const EVENT_SESSION_TURN: &str = "session/event-turn";
const EVENT_SESSION_ASSISTANT: &str = "session/event-assistant";
const EVENT_SESSION_SANDBOX: &str = "session/event-sandbox";
const EVENT_SESSION_AUTO_RESUME: &str = "session/event-auto-resume";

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
                let _outcome = fr_timeout::WaitToken::new().wait_for(PUMP_TICK);
                relay(&rt, &ctx, drain_records(&rt, &ctx));
            }
        })
        .expect("the pump lane spawns");
    (handle, stop)
}

/// The final drain at shutdown: consume the mirror lane and dispatch every
/// record to completion.
///
/// Both legs are awaited. The drain is destructive (fr-session's
/// `OutboundLog::drain` pops the rows and replies only the next cursors),
/// so dropping an unpolled dispatch future loses the record permanently
/// instead of deferring it; a fire-and-forget tail tick can lose the last
/// turn/end or disposed edge to process exit. The projection cache's
/// durable checkpoint must observe that edge (REQ-FR-SESSION-23), which is
/// why the caller runs this before the checkpoint flush.
///
/// The caller must have quiesced the pump lane first: the drain is
/// single-consumer by contract (Q43-A), and a concurrent tail tick would
/// take the records out of this drain's reach.
pub async fn final_drain(ctx: &Context) {
    let Ok(invoker) = ctx.require::<Invoker>("session-persistence") else {
        return;
    };
    // A shutdown-time drain failure has no live consumer to report to; the
    // lane is advisory and the in-crate synchronous path owns persistence
    // correctness.
    let Ok(reply) = invoker.call(METHOD_SESSION_DRAIN, b"{}".to_vec()).await else {
        return;
    };
    for (name, payload) in decode_records(&reply) {
        if name == EVENT_SESSION {
            // Shutdown drains must reach the targeted observer faces too:
            // the last turn/end or session/title otherwise only reaches the
            // full transcript mirror, leaving auto-resume/goal markers stale.
            let routes = session_event_routes(&payload);
            let _dispatched = ctx.serial(&name, payload).await;
            for (route, body) in routes {
                let _dispatched = ctx.serial(route, body).await;
            }
        } else {
            let _dispatched = ctx.serial(&name, payload).await;
        }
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
        if name == EVENT_SESSION {
            // The full transcript mirror stays verbatim for the TUI face.
            // Metadata observers get targeted faces carrying only the event
            // kinds (and fields) they actually fold, instead of every event
            // being deep-cloned and re-serialized across six plugin lanes.
            let routes = session_event_routes(&payload);
            ctx.emit(&name, payload);
            for (route, body) in routes {
                ctx.emit(route, body);
            }
        } else {
            // Re-emit verbatim: the record payload crosses unchanged (the
            // fr-session Q43-A contract names the pump as the relay).
            ctx.emit(&name, payload);
        }
    }
}

/// The minimal `{sessionId, event}` envelope carrying only the identity
/// fields (type/seq/time), optionally with a compact `data` object.
fn session_event_envelope(
    payload: &serde_json::Value,
    event: &serde_json::Value,
    data: Option<serde_json::Value>,
) -> serde_json::Value {
    let mut slim = serde_json::Map::new();
    for key in ["type", "seq", "time"] {
        if let Some(value) = event.get(key) {
            slim.insert(key.to_owned(), value.clone());
        }
    }
    if let Some(data) = data {
        slim.insert("data".to_owned(), data);
    }
    serde_json::json!({
        "sessionId": payload.get("sessionId").cloned().unwrap_or(serde_json::Value::Null),
        "event": serde_json::Value::Object(slim),
    })
}

/// Builds the targeted metadata faces for one full `session/event` record:
/// the projection-cache count row (every event), plus only the consumer
/// faces that actually read this event kind.
fn session_event_routes(payload: &serde_json::Value) -> Vec<(&'static str, serde_json::Value)> {
    let Some(event) = payload.get("event").filter(|event| event.is_object()) else {
        return vec![(EVENT_SESSION_COUNT, payload.clone())];
    };
    let kind = event
        .get("type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let count = session_event_envelope(payload, event, None);
    let mut routes = vec![(EVENT_SESSION_COUNT, count)];
    match kind {
        "turn/start" | "turn/end" => {
            let turn = event.get("data").and_then(|data| data.get("turn")).cloned();
            let data = turn.map_or_else(
                || serde_json::json!({}),
                |turn| serde_json::json!({ "turn": turn }),
            );
            routes.push((
                EVENT_SESSION_TURN,
                session_event_envelope(payload, event, Some(data)),
            ));
            routes.push((
                EVENT_SESSION_PROJECTION,
                projection_event_envelope(payload, event, kind),
            ));
            routes.push((EVENT_SESSION_AUTO_RESUME, payload.clone()));
        }
        "session/title" => {
            routes.push((EVENT_SESSION_AUTO_RESUME, payload.clone()));
        }
        "user/message" => {
            routes.push((EVENT_SESSION_TITLE, payload.clone()));
            routes.push((
                EVENT_SESSION_PROJECTION,
                projection_event_envelope(payload, event, kind),
            ));
        }
        "request/header" => {
            routes.push((
                EVENT_SESSION_TITLE,
                session_event_envelope(payload, event, Some(title_header_data(event))),
            ));
            routes.push((
                EVENT_SESSION_PROJECTION,
                projection_event_envelope(payload, event, kind),
            ));
        }
        "todo/write" | "goal/change" | "tool/call" | "tool/result" | "tool/ptc-dispatch"
        | "command/run" | "command/done" | "plan/mode" => {
            routes.push((
                EVENT_SESSION_PROJECTION,
                projection_event_envelope(payload, event, kind),
            ));
        }
        "sandbox/mode" => {
            let data = event
                .get("data")
                .and_then(|data| data.get("mode"))
                .cloned()
                .map_or_else(
                    || serde_json::json!({}),
                    |mode| serde_json::json!({ "mode": mode }),
                );
            routes.push((
                EVENT_SESSION_SANDBOX,
                session_event_envelope(payload, event, Some(data)),
            ));
        }
        "assistant/message" => {
            routes.push((
                EVENT_SESSION_ASSISTANT,
                session_event_envelope(payload, event, None),
            ));
        }
        _ => {}
    }
    routes
}

/// Copies every top-level data key outside `removed`, so producer-added
/// fields stay verbatim even when the known bulky fields are replaced.
fn copy_extra_fields(
    source: &serde_json::Map<String, serde_json::Value>,
    removed: &[&str],
) -> serde_json::Map<String, serde_json::Value> {
    source
        .iter()
        .filter(|(key, _)| !removed.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

/// The projection folds only read a handful of fields per event kind; this
/// builds the narrow data object they consume instead of deep-cloning the
/// full row (notably `request/header`'s ~58 KiB tool catalog and `tool/call`
/// arguments for non-question tools).
#[expect(
    clippy::too_many_lines,
    reason = "the per-event-kind projection slim table mirrors the pump route match in one place"
)]
fn projection_data(event: &serde_json::Value, kind: &str) -> serde_json::Value {
    let Some(data) = event.get("data").and_then(serde_json::Value::as_object) else {
        return serde_json::json!({});
    };
    match kind {
        "turn/start" => data.get("turn").map_or_else(
            || serde_json::json!({}),
            |turn| serde_json::json!({ "turn": turn }),
        ),
        "turn/end" => {
            // The goal-round driver consumes `reason` (max-tokens disarm,
            // user-abort pause, disposed disarm); the bare turn id is not
            // enough, so the projection row keeps the reason verbatim while
            // the workspace-changes turn face stays minimal.
            let mut slim = serde_json::Map::new();
            if let Some(turn) = data.get("turn") {
                slim.insert("turn".to_owned(), turn.clone());
            }
            if let Some(reason) = data.get("reason") {
                slim.insert("reason".to_owned(), reason.clone());
            }
            serde_json::Value::Object(slim)
        }
        "todo/write" | "goal/change" | "tool/ptc-dispatch" => {
            serde_json::Value::Object(data.clone())
        }
        "user/message" => {
            let mut slim = copy_extra_fields(data, &["source", "content"]);
            if let Some(source) = data.get("source") {
                slim.insert("source".to_owned(), source.clone());
            }
            serde_json::Value::Object(slim)
        }
        "request/header" => {
            let tools = event
                .pointer("/data/header/tools")
                .and_then(serde_json::Value::as_array)
                .map(|tools| {
                    tools
                        .iter()
                        .filter(|tool| {
                            tool.get("name").and_then(serde_json::Value::as_str)
                                == Some("ask_user_question")
                        })
                        .map(|tool| {
                            let timed = tool
                                .get("parameters")
                                .and_then(|parameters| parameters.get("properties"))
                                .and_then(|properties| properties.get("timedWait"))
                                .is_some();
                            let mut slim = serde_json::Map::new();
                            slim.insert(
                                "name".to_owned(),
                                serde_json::Value::String("ask_user_question".to_owned()),
                            );
                            if timed {
                                slim.insert(
                                    "parameters".to_owned(),
                                    serde_json::json!({"properties": {"timedWait": null}}),
                                );
                            }
                            serde_json::Value::Object(slim)
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            serde_json::json!({ "header": { "tools": tools } })
        }
        "tool/call" => {
            let mut slim =
                copy_extra_fields(data, &["name", "callId", "arguments", "turn", "step"]);
            if let Some(name) = data.get("name") {
                slim.insert("name".to_owned(), name.clone());
            }
            if data.get("name").and_then(serde_json::Value::as_str) == Some("ask_user_question") {
                for key in ["callId", "arguments"] {
                    if let Some(value) = data.get(key) {
                        slim.insert(key.to_owned(), value.clone());
                    }
                }
            }
            serde_json::Value::Object(slim)
        }
        "tool/result" => {
            let mut slim = copy_extra_fields(data, &["message", "error", "meta", "turn", "step"]);
            if let Some(message) = data.get("message").and_then(serde_json::Value::as_object) {
                let mut narrow = serde_json::Map::new();
                for key in ["toolCallId", "isError"] {
                    if let Some(value) = message.get(key) {
                        narrow.insert(key.to_owned(), value.clone());
                    }
                }
                if let Some(content) = message.get("content") {
                    narrow.insert("content".to_owned(), content.clone());
                }
                slim.insert("message".to_owned(), serde_json::Value::Object(narrow));
            }
            if let Some(error) = data.get("error") {
                slim.insert("error".to_owned(), error.clone());
            }
            serde_json::Value::Object(slim)
        }
        "command/run" | "command/done" => {
            let mut slim = copy_extra_fields(data, &["name", "args", "commandId", "kind"]);
            for key in ["name", "args", "commandId", "kind"] {
                if let Some(value) = data.get(key) {
                    slim.insert(key.to_owned(), value.clone());
                }
            }
            serde_json::Value::Object(slim)
        }
        "plan/mode" => data.get("active").map_or_else(
            || serde_json::json!({}),
            |active| serde_json::json!({ "active": active }),
        ),
        _ => serde_json::Value::Object(data.clone()),
    }
}

/// The title listener reads only the model route from a `request/header`
/// row; dropping the tool catalog keeps the title mirror small.
fn title_header_data(event: &serde_json::Value) -> serde_json::Value {
    let config = event
        .pointer("/data/header/config")
        .and_then(serde_json::Value::as_object);
    let Some(config) = config else {
        return serde_json::json!({});
    };
    let mut narrow = serde_json::Map::new();
    if let Some(provider) = config.get("provider") {
        narrow.insert("provider".to_owned(), provider.clone());
    }
    if let Some(model) = config.get("model") {
        narrow.insert("model".to_owned(), model.clone());
    }
    serde_json::json!({ "header": { "config": narrow } })
}

fn projection_event_envelope(
    payload: &serde_json::Value,
    event: &serde_json::Value,
    kind: &str,
) -> serde_json::Value {
    session_event_envelope(payload, event, Some(projection_data(event, kind)))
}

/// Drains the session mirror lane into `(event name, payload)` pairs (the
/// mirror-lane read rides a lane-sanctioned blocking drive).
fn drain_records(rt: &tokio::runtime::Handle, ctx: &Context) -> Vec<(String, serde_json::Value)> {
    let Ok(invoker) = ctx.require::<Invoker>("session-persistence") else {
        return Vec::new();
    };
    let Ok(reply) = drive_on_lane(rt, invoker.call(METHOD_SESSION_DRAIN, b"{}".to_vec())) else {
        return Vec::new();
    };
    decode_records(&reply)
}

/// Decodes one drain reply into `(event name, payload)` pairs: the record
/// kind names the `session/*` bus event, and the payload crosses verbatim.
fn decode_records(reply: &[u8]) -> Vec<(String, serde_json::Value)> {
    #[derive(serde::Deserialize)]
    struct DrainEnvelope {
        #[serde(default)]
        records: Vec<DrainRecord>,
    }
    #[derive(serde::Deserialize)]
    struct DrainRecord {
        kind: String,
        #[serde(default)]
        payload: serde_json::Value,
    }
    let Ok(envelope) = serde_json::from_slice::<DrainEnvelope>(reply) else {
        return Vec::new();
    };
    envelope
        .records
        .into_iter()
        .map(|record| (format!("session/{}", record.kind), record.payload))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::mpsc;
    use std::time::Duration;

    use dougong::{BoxFuture, Invoker, Listener, Next};

    use super::{final_drain, relay, session_event_routes};

    /// A provider serving one fixed drain reply; the selector is the
    /// session-persistence drain method (8).
    struct DrainReply(Vec<u8>);

    impl dougong::Invoke for DrainReply {
        fn call(&self, method: u32, _payload: Vec<u8>) -> BoxFuture<dougong::Result<Vec<u8>>> {
            assert_eq!(method, 8, "the final drain calls the mirror drain face");
            let reply = self.0.clone();
            Box::pin(async move { Ok(reply) })
        }
    }

    /// The shutdown drain delivers instead of discarding: the lane's reply
    /// is destructive, so an unawaited dispatch future would lose the last
    /// `turn/end` or `disposed` edge permanently (REQ-FR-SESSION-23).
    #[test]
    fn final_drain_dispatches_the_last_records_to_completion() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("the test runtime builds");
        let ctx = dougong::Context::new();
        let seen: Arc<std::sync::Mutex<Vec<String>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let listener: Listener = Arc::new(move |_ctx, payload: serde_json::Value, _next: Next| {
            let sink = Arc::clone(&sink);
            Box::pin(async move {
                let kind = payload
                    .get("sessionId")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                sink.lock().expect("the probe sink").push(kind);
                Ok(serde_json::Value::Null)
            }) as BoxFuture<dougong::Result<serde_json::Value>>
        });
        let reply = serde_json::to_vec(&serde_json::json!({
            "records": [
                {"kind": "disposed", "payload": {"sessionId": "s1"}},
                {"kind": "event", "payload": {
                    "sessionId": "s2",
                    "event": {
                        "type": "turn/end",
                        "seq": 7,
                        "time": 8,
                        "data": {"turn": 1, "reason": {"kind": "max-tokens"}},
                    },
                }},
            ],
        }))
        .expect("the drain reply encodes");
        let routed: Arc<std::sync::Mutex<Vec<(String, serde_json::Value)>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let route_listener = |route: &'static str| {
            let sink = Arc::clone(&routed);
            Arc::new(
                move |_ctx: dougong::Context, payload: serde_json::Value, _next: Next| {
                    let sink = Arc::clone(&sink);
                    Box::pin(async move {
                        sink.lock()
                            .expect("route sink")
                            .push((route.to_owned(), payload));
                        Ok(serde_json::Value::Null)
                    }) as BoxFuture<dougong::Result<serde_json::Value>>
                },
            ) as Listener
        };
        rt.block_on(async {
            let _listeners = ctx
                .on("session/disposed", Arc::clone(&listener))
                .await
                .expect("the disposed probe registers");
            let _event_listeners = ctx
                .on("session/event", listener)
                .await
                .expect("the event probe registers");
            let _auto_listeners = ctx
                .on("session/event-auto-resume", route_listener("auto"))
                .await
                .expect("the auto-resume face probe registers");
            let _projection_listeners = ctx
                .on("session/event-projection", route_listener("projection"))
                .await
                .expect("the projection face probe registers");
            ctx.provide(
                "session-persistence",
                Invoker::new(Arc::new(DrainReply(reply))),
            )
            .await
            .expect("the drain provider mounts");
        });
        rt.block_on(final_drain(&ctx));
        let mut seen = seen.lock().expect("the probe sink");
        seen.sort();
        assert_eq!(
            *seen,
            vec!["s1".to_owned(), "s2".to_owned()],
            "both drained records reached their listeners before shutdown returned"
        );
        let routed = routed.lock().expect("route sink");
        let auto = routed
            .iter()
            .find(|(route, _)| route == "auto")
            .expect("the auto-resume face received the drained turn/end");
        assert_eq!(auto.1["event"]["data"]["reason"]["kind"], "max-tokens");
        let projection = routed
            .iter()
            .find(|(route, _)| route == "projection")
            .expect("the projection face received the drained turn/end");
        assert_eq!(
            projection.1["event"]["data"],
            serde_json::json!({"turn": 1, "reason": {"kind": "max-tokens"}})
        );
        drop(routed);
    }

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

    /// Targeted metadata routing: every event feeds the projection cache's
    /// count row, while bulky observer faces only reach the consumer that
    /// actually folds that event kind (no six-lane fan-out per session row).
    #[test]
    fn session_event_routes_are_targeted_by_consumer() {
        let record = |kind: &str, data: serde_json::Value| {
            serde_json::json!({
                "sessionId": "s1",
                "event": {
                    "type": kind,
                    "seq": 7,
                    "time": 8,
                    "data": data,
                },
            })
        };
        let routes = session_event_routes(&record(
            "assistant/message",
            serde_json::json!({"turn": 1, "step": 2, "message": {"content": "x".repeat(4096)}}),
        ));
        let names: Vec<&str> = routes.iter().map(|(name, _)| *name).collect();
        assert_eq!(
            names,
            vec!["session/event-count", "session/event-assistant"]
        );
        assert!(
            routes[1].1["event"].get("data").is_none(),
            "minimal assistant row"
        );
        assert!(
            serde_json::to_string(&routes[0].1)
                .expect("count row")
                .len()
                < 200,
            "count row is identity-only"
        );

        let routes = session_event_routes(&record("tool/result", serde_json::json!({"x": 1})));
        let names: Vec<&str> = routes.iter().map(|(name, _)| *name).collect();
        assert_eq!(
            names,
            vec!["session/event-count", "session/event-projection"]
        );
        assert_eq!(routes[1].1["event"]["data"]["x"], 1);

        let routes = session_event_routes(&record(
            "turn/end",
            serde_json::json!({"turn": 3, "reason": {"kind": "aborted", "reason": {"kind": "disposed"}}}),
        ));
        let names: Vec<&str> = routes.iter().map(|(name, _)| *name).collect();
        assert_eq!(
            names,
            vec![
                "session/event-count",
                "session/event-turn",
                "session/event-projection",
                "session/event-auto-resume"
            ]
        );
        assert_eq!(
            routes[1].1["event"]["data"],
            serde_json::json!({"turn": 3}),
            "the workspace-changes turn face stays minimal"
        );

        let routes = session_event_routes(&record("turn/start", serde_json::json!({"turn": 1})));
        let names: Vec<&str> = routes.iter().map(|(name, _)| *name).collect();
        assert_eq!(
            names,
            vec![
                "session/event-count",
                "session/event-turn",
                "session/event-projection",
                "session/event-auto-resume"
            ]
        );

        let routes = session_event_routes(&record(
            "sandbox/mode",
            serde_json::json!({"mode": "read-only"}),
        ));
        let names: Vec<&str> = routes.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, vec!["session/event-count", "session/event-sandbox"]);
        assert_eq!(
            routes[1].1["event"]["data"],
            serde_json::json!({"mode": "read-only"})
        );

        let routes = session_event_routes(&record(
            "step/start",
            serde_json::json!({"turn": 1, "step": 2}),
        ));
        assert_eq!(
            routes.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
            vec!["session/event-count"]
        );
    }

    #[test]
    fn session_event_routes_keep_turn_end_reason_for_projection() {
        let payload = serde_json::json!({
            "sessionId": "s1",
            "event": {
                "type": "turn/end",
                "seq": 7,
                "time": 8,
                "data": {"turn": 3, "reason": {"kind": "max-tokens"}},
            },
        });
        let routes = session_event_routes(&payload);
        let projection = routes
            .iter()
            .find(|(name, _)| *name == "session/event-projection")
            .expect("the projection route exists");
        assert_eq!(
            projection.1["event"]["data"],
            serde_json::json!({"turn": 3, "reason": {"kind": "max-tokens"}}),
            "a missing reason would make the goal driver miss max-tokens/disposed aborts"
        );
    }

    #[test]
    fn session_event_routes_route_session_title_only_to_auto_resume() {
        let payload = serde_json::json!({
            "sessionId": "s1",
            "event": {
                "type": "session/title",
                "seq": 9,
                "time": 10,
                "data": {"title": "Renamed"},
            },
        });
        let routes = session_event_routes(&payload);
        assert_eq!(
            routes.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
            vec!["session/event-count", "session/event-auto-resume"],
            "title changes must not wake the full transcript/title faces"
        );
        assert_eq!(
            routes[1].1, payload,
            "the auto-resume face carries the event row"
        );
    }

    #[test]
    fn session_event_routes_keep_unobserved_events_count_only() {
        let payload = serde_json::json!({
            "sessionId": "s1",
            "event": {"type": "step/end", "seq": 3, "time": 4, "data": {"turn": 1}},
        });
        let routes = session_event_routes(&payload);
        assert_eq!(
            routes.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
            vec!["session/event-count"],
            "an event without a consumer face never fans out"
        );
    }

    #[test]
    fn session_event_routes_tolerate_a_record_without_event_object() {
        let payload = serde_json::json!({"sessionId": "s1", "event": "malformed"});
        let routes = session_event_routes(&payload);
        assert_eq!(
            routes.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
            vec!["session/event-count"],
            "a malformed row degrades to the identity-only count face instead of panicking"
        );
    }
}
