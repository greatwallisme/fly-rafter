use super::{BusEvent, RunnerDeps, Sinks, encode, require};
use crate::json_stream::JsonSink;
use fr_agent_loop::phase::AgentStatus;
use fr_wire::call_config::Failure;
use fr_wire::event::SessionEvent;
use fr_wire::event::SessionEventData;
use fr_wire::event::SessionHeader;
use fr_wire::services::agent;
use fr_wire::services::session_persistence as persistence;
use fr_wire::services::session_query;
use fr_wire::services::subagents;
use std::collections::BTreeMap;

/// One observation snapshot the adoption checks read.
pub(super) struct Observation {
    /// The session header.
    pub(super) header: SessionHeader,
    /// The durable events the snapshot carries.
    pub(super) events: Vec<SessionEvent>,
}

/// Decodes one observation reply (`{"source","header","inheritedEventCount","events",...}`).
pub(super) fn decode_observation(reply: &[u8]) -> Result<Observation, String> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Reply {
        header: SessionHeader,
        events: Vec<SessionEvent>,
    }
    let reply: Reply =
        serde_json::from_slice(reply).map_err(|error| format!("observation decode: {error}"))?;
    Ok(Observation {
        header: reply.header,
        events: reply.events,
    })
}

/// Decodes one log read reply (`{"events","total","header",...}`).
pub(super) fn decode_read(reply: &[u8]) -> Result<(Vec<SessionEvent>, u64), String> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Reply {
        events: Vec<SessionEvent>,
        total: u64,
    }
    let reply: Reply =
        serde_json::from_slice(reply).map_err(|error| format!("log read decode: {error}"))?;
    Ok((reply.events, reply.total))
}

/// Reads the session's durable log length (the dsh `session.seq` read).
pub(super) fn read_total(deps: &RunnerDeps, session_id: &str) -> Result<u64, String> {
    // An empty range returns the authoritative length without shipping the
    // whole log (a full read can exceed the cross-plugin reply ceiling on
    // long sessions).
    let payload = encode(
        &serde_json::json!({ "id": session_id, "from": 0, "to": 0 }),
        "log read",
    )?;
    let reply = require(
        deps,
        persistence::SERVICE_NAME,
        persistence::METHOD_SESSION_READ,
        &payload,
    )?;
    let (_, total) = decode_read(&reply)?;
    Ok(total)
}

/// Whether any descendant of the session is still progressing (the dsh
/// `subagents?.waitForChildren` projection over the wire join probe).
///
/// The probe is advisory and fail-soft: an absent service reads as "no
/// children" (the dsh optional-chaining face — a headless composition
/// without the subagent plugin must not hang the run). `present` caches
/// the positive capability: once the subagents service answered
/// anything, a query error reads as "still progressing" so the loop
/// retries instead of completing under a late settlement (the
/// closing-message teardown race).
pub(super) fn children_progressing(
    deps: &RunnerDeps,
    session_id: &str,
    present: &mut bool,
) -> bool {
    let Ok(payload) = encode(
        &serde_json::json!({ "sessionId": session_id }),
        "children probe",
    ) else {
        return false;
    };
    let Ok(reply) = require(
        deps,
        subagents::SERVICE_NAME,
        subagents::METHOD_WAIT_FOR_CHILDREN,
        &payload,
    ) else {
        if *present {
            return true;
        }
        *present = service_present(deps, subagents::SERVICE_NAME, subagents::METHOD_DESCRIBE);
        return *present;
    };
    *present = true;
    let Ok(reply): Result<serde_json::Value, _> = serde_json::from_slice(&reply) else {
        return false;
    };
    reply
        .get("progressing")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

/// One `agent/status` reply as the settle gate reads it.
///
/// Decoded through `AgentStatus` (the same vocabulary the agent service
/// serializes) so a status rename or an added variant is a compile error
/// here instead of a silent never-settles hang.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct StatusReply {
    pub(super) status: AgentStatus,
    /// Undrained commands or spliced inbox work still awaiting the loop;
    /// absent on an idle reply (the additive field rides only when true).
    #[serde(default)]
    pub(super) scheduled: bool,
}

/// The synchronous whenIdle fence (decision 46's query face): the
/// event-observed status lags the queue — a settlement notice enqueued
/// between the turns publishes no new event until the queued turn's
/// driver wakes — so the completion check must probe the agent's query
/// face, whose additive `scheduled` flag folds undrained commands and
/// unclaimed inbox work into the wait.
///
/// Fail-soft ONLY while the service is absent (a headless composition
/// without the agent plugin must not hang the run). `present` caches the
/// positive capability: once the agent service answered anything, a
/// query error is a transient contention (the settlement-notice turn's
/// startup window) and reads as NOT settled so the loop retries; the
/// negative is never cached, so one unlucky describe error cannot
/// permanently disable the fence for this run.
pub(super) fn agent_settled(deps: &RunnerDeps, session_id: &str, present: &mut bool) -> bool {
    let Ok(payload) = encode(
        &serde_json::json!({ "sessionId": session_id }),
        "agent status probe",
    ) else {
        return true;
    };
    let Ok(reply) = require(deps, agent::SERVICE_NAME, agent::METHOD_STATUS, &payload) else {
        if *present {
            return false;
        }
        *present = service_present(deps, agent::SERVICE_NAME, agent::METHOD_DESCRIBE);
        return !*present;
    };
    *present = true;
    // Fail-closed, and typed: only the positive `idle` word reads as
    // settled (dsh requires `agent.status === 'idle'`, `index.ts:372`).
    // Decoding through `AgentStatus` rather than a string literal makes a
    // vocabulary change a compile error instead of a silent never-settles
    // hang; a reply that fails to decode holds the wait.
    serde_json::from_slice::<StatusReply>(&reply)
        .is_ok_and(|value| value.status == AgentStatus::Idle && !value.scheduled)
}

/// Whether the session's current goal is active and armed (the goal-round
/// driver's continuation obligation). A missing service, refusal, or
/// malformed reply holds the wait when the service is present (bounded by
/// the caller's budget); an absent service reads as no pending goal.
pub(super) fn goal_armed(deps: &RunnerDeps, session_id: &str, present: &mut bool) -> bool {
    let Ok(payload) = encode(&serde_json::json!({ "agent": session_id }), "goal probe") else {
        return true;
    };
    let Ok(reply) = require(
        deps,
        fr_wire::services::goals::SERVICE_NAME,
        fr_wire::services::goals::METHOD_GET,
        &payload,
    ) else {
        // A present service whose query fails transiently holds the wait
        // (the agent_settled latch); an absent service means no goals.
        if *present {
            return true;
        }
        *present = service_present(
            deps,
            fr_wire::services::goals::SERVICE_NAME,
            fr_wire::services::goals::METHOD_DESCRIBE,
        );
        return *present;
    };
    *present = true;
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&reply) else {
        return true;
    };
    if value.get("error").is_some() {
        return true;
    }
    value
        .pointer("/goal/phase")
        .and_then(serde_json::Value::as_str)
        == Some("active")
        && value
            .pointer("/goal/activation")
            .and_then(serde_json::Value::as_str)
            == Some("armed")
}

/// Whether the named service answers its describe face (the capability
/// probe behind the fence's fail-soft legs: only an ABSENT service reads
/// as "nothing to wait for"; a present service whose query errors
/// transiently must hold the wait, or the runner tears the agent down
/// under a queued turn — the `acp_delegate` closing-message flake).
pub(super) fn service_present(deps: &RunnerDeps, service: &str, describe_method: u32) -> bool {
    deps.outbound
        .require(service, describe_method, b"{}")
        .is_ok()
}

/// Probes the driver registry without minting a mailbox (the no-create
/// live read, the dsh `agents.get` face).
pub(super) fn live_probe(deps: &RunnerDeps, session_id: &str) -> Result<bool, String> {
    #[derive(serde::Deserialize)]
    struct Reply {
        live: bool,
    }
    let payload = encode(
        &serde_json::json!({ "sessionId": session_id }),
        "live probe",
    )?;
    let reply = require(deps, agent::SERVICE_NAME, agent::METHOD_LIVE, &payload)?;
    let reply: Reply =
        serde_json::from_slice(&reply).map_err(|error| format!("live probe decode: {error}"))?;
    Ok(reply.live)
}

/// Reads one exact observation through the session-query face.
pub(super) fn observe(deps: &RunnerDeps, session_id: &str) -> Result<Observation, String> {
    let payload = encode(&serde_json::json!({ "id": session_id }), "observe")?;
    let reply = require(
        deps,
        session_query::SERVICE_NAME,
        session_query::METHOD_OBSERVE,
        &payload,
    )?;
    decode_observation(&reply)
}

/// The runner's own view of the consumed stream: the status mirror, the
/// post-followup claim latch, the failure tracker, and the projection
/// catch-up counters. All state flows through this one consumer, so the
/// whenIdle wait is race-free by construction (events arrive in order per
/// name and every observation happens on the consuming thread).
#[derive(Debug, Default)]
pub(super) struct Observer {
    /// The last `agent/status` seen for the session.
    pub(super) status: Option<AgentStatus>,
    /// Whether a Running flip was seen since the followup was submitted.
    pub(super) running_latched: bool,
    /// The uncured `agent/error` (the dsh failure tracker: cleared by the
    /// first same-session `turn/end` at or past the failure offset).
    pub(super) failure: Option<(Failure, u64)>,
    /// The next run-slice seq the JSON projection expects (the ordered
    /// gate); `None` in default mode, where nothing is projected live.
    pub(super) next_seq: Option<u64>,
    /// Run-slice events that arrived out of order. The live lane projects
    /// only a contiguous prefix; the durable log supersedes this map at
    /// collection time (it also fills mid-slice gaps).
    pub(super) pending: BTreeMap<u64, Box<SessionEvent>>,
    /// An inbox splice landed whose followup turn has not committed idle
    /// yet (the dsh `whenIdle` drains scheduled work before resolving;
    /// the log mirror cannot see the driver's queued decision, so the
    /// splice announces it).
    pub(super) splice_pending: bool,
}

/// Feeds one run-slice event to the JSON projection when the mode has one.
pub(super) fn project_event<O: JsonSink>(event: &SessionEvent, sinks: &mut Sinks<'_, O>) {
    if let Some(projection) = sinks.projection.as_mut() {
        projection.observe(event);
    }
}

/// Whether one `agent/inbox/spliced` event removed queued work as a
/// cancellation (`outcome: "canceled"`): that splice consumes the queued
/// followup instead of promising one, so it must clear the pending flag
/// (foundation.md item 8).
///
/// The word is stamped by every discarding deletion, which includes the
/// driver's own pre-step instruction sweep (`driver.rs`'s `remove`). That is
/// safe here only because the settle gate also reads the agent service's
/// additive `scheduled` flag, which covers a non-empty pending inbox
/// (`fr-agent-loop` `METHOD_STATUS`): clearing this flag mid-turn cannot
/// settle the run early while the inbox still holds work. If that flag is
/// ever removed, this predicate must learn to distinguish the driver sweep
/// from the user cancel.
pub(super) fn splice_is_canceled(event: &SessionEvent) -> bool {
    let SessionEventData::Unknown(unknown) = &event.data else {
        return false;
    };
    unknown
        .data
        .get("outcome")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|outcome| outcome == "canceled")
}

impl Observer {
    /// Absorbs one bus event, feeding the sinks it owns.
    pub(super) fn absorb<O: JsonSink, E: JsonSink>(
        &mut self,
        event: BusEvent,
        session_id: &str,
        sinks: &mut Sinks<'_, O>,
        err: &mut E,
    ) {
        match event {
            BusEvent::Status {
                session_id: subject,
                status,
            } => {
                if subject != session_id {
                    return;
                }
                if status == AgentStatus::Running {
                    self.running_latched = true;
                }
                self.status = Some(status);
            }
            BusEvent::Failure {
                session_id: subject,
                seq,
                error,
            } => {
                if subject != session_id {
                    return;
                }
                self.failure = Some((error, seq));
            }
            BusEvent::Frames {
                session_id: subject,
                frames,
            } => {
                // A foreign session's frames never reach this run's
                // reasoning feed: one process may host an in-process
                // subagent child beside the observed session.
                if subject != session_id {
                    return;
                }
                let Some(reasoning) = sinks.reasoning.as_mut() else {
                    return;
                };
                for frame in &frames {
                    reasoning.observe(frame, err);
                }
            }
            BusEvent::SessionEvent {
                session_id: subject,
                event,
            } => {
                if subject != session_id {
                    return;
                }
                let seq = event.seq.get();
                // The failure cure: the first same-session terminal at or
                // past the failure offset (the dsh tracker).
                if event.event_type() == "turn/end" {
                    // The turn cycle committed: any splice it consumed is
                    // drained, and the tracker cures at or past the offset.
                    self.splice_pending = false;
                    if let Some((_, at_offset)) = self.failure
                        && seq >= at_offset
                    {
                        self.failure = None;
                    }
                } else if event.event_type() == "agent/inbox/spliced" {
                    // A next-turn splice announces queued driver work: the
                    // idle mirror must not settle before that turn cycle.
                    // A splice that REMOVED queued work (cancel's
                    // `outcome: "canceled"` discard) clears the pending
                    // flag again — otherwise a cancel with a non-empty
                    // inbox leaves the flag latched forever and the idle
                    // gate never settles (foundation.md item 8).
                    self.splice_pending = !splice_is_canceled(&event);
                }
                // Ordered projection: the live lane projects only a
                // contiguous prefix of the run slice; an out-of-order
                // event waits for its gap, and the durable log fills any
                // gap that never closes.
                let Some(next) = self.next_seq else {
                    return;
                };
                if seq < next {
                    return;
                }
                if seq == next {
                    project_event(&event, sinks);
                    self.next_seq = Some(next.saturating_add(1));
                    self.drain_pending(sinks);
                } else {
                    self.pending.entry(seq).or_insert(event);
                }
            }
        }
    }

    /// Projects every buffered event that now extends the contiguous
    /// prefix.
    pub(super) fn drain_pending<O: JsonSink>(&mut self, sinks: &mut Sinks<'_, O>) {
        while let Some(next) = self.next_seq {
            let Some(event) = self.pending.remove(&next) else {
                break;
            };
            project_event(&event, sinks);
            self.next_seq = Some(next.saturating_add(1));
        }
    }

    /// Parks the runner until the turn cycle the followup started has
    /// committed idle (the event-driven `whenIdle`): the no-news state is
    /// idle (the driver starts idle and only ever publishes flips), so
    /// before any activity is pending this returns immediately; after a
    /// followup it waits for the claim first, then the idle commit.
    /// Returns `false` when the bus closed (the composition is tearing
    /// down): every caller aborts the run quietly.
    pub(super) fn wait_turn_cycle<O: JsonSink, E: JsonSink>(
        &mut self,
        deps: &RunnerDeps,
        session_id: &str,
        expect_activity: bool,
        sinks: &mut Sinks<'_, O>,
        err: &mut E,
    ) -> bool {
        while {
            let idle = self.status.is_none_or(|status| status == AgentStatus::Idle)
                && !self.splice_pending;
            !idle || (expect_activity && !self.running_latched)
        } {
            let Some(event) = deps.bus.pop_wait() else {
                return false;
            };
            self.absorb(event, session_id, sinks, err);
        }
        true
    }
}
