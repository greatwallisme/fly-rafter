// Rust guideline compliant 2026-11-23
//! The stream downlink queues and the assistant-stream fold.
//!
//! REQ-FR-WEB-SESSION-STREAM-2/4; appendix v3 §6.1; dsh `stream-server.ts`'s
//! per-stream iterator plus `session-controller/assistant-stream.ts`'s
//! `SessionAssistantStreamAccumulator`.
//!
//! A cross-dylib call cannot push to a socket, so a stream's later frames wait
//! in a per-stream queue the carrier drains by polling (`typertGateway#mux-poll`).
//! The queue is the downlink half of the mux table: the carrier owns the socket,
//! the gateway owns what is due on each logical stream.
//!
//! The fold keeps process-local assistant presentation state for reconnect
//! openings. It follows dsh's accumulator exactly: a `start` at `revision==1`
//! after some other revision resets first; a revision that is not `current+1`
//! starts a new generation; a `chunk` whose index is not the dense next index
//! abandons the attempt. Forwarding is independent of folding (dsh pushes every
//! frame to followers and folds in a separate listener), so a follower gets each
//! frame past its opening cut whether or not the fold kept it.

use std::collections::{BTreeMap, VecDeque};

use serde_json::{Value, json};

use crate::frames::{RemoteStreamFailure, ServerFrame};

/// What one poll returns: the queued frames in enqueue order, and the stream ids
/// the Host has terminated (their terminal frame was delivered, so the carrier
/// must drop them).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PollOutcome {
    /// Every queued downlink frame, in enqueue order.
    pub downlinks: Vec<String>,
    /// The ids now fully terminated (delivered and dropped).
    pub closed: Vec<String>,
}

/// The live-tail subscription an adapter returns for a stream endpoint (the
/// durable events continue the stream; the assistant flag opts into the fold
/// frames).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Follow {
    /// The session whose `session/event` continue the stream.
    pub session_id: String,
    /// The first durable seq the gateway must expect.
    pub next_seq: i64,
    /// Whether assistant frames are forwarded too.
    pub include_assistant: bool,
}

impl Follow {
    /// Decodes one adapter reply's `follow` document (`null` = no live tail).
    ///
    /// # Errors
    ///
    /// A malformed subscription fails (the caller answers `gateway/internal`).
    pub fn from_value(value: &Value) -> Result<Option<Self>, String> {
        if value.is_null() {
            return Ok(None);
        }
        let session_id = value
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| "stream follow subscription carries no sessionId".to_owned())?;
        let next_seq = value
            .get("nextSeq")
            .and_then(Value::as_i64)
            .ok_or_else(|| "stream follow subscription carries no nextSeq".to_owned())?;
        let include_assistant = value
            .get("includeAssistant")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        Ok(Some(Self {
            session_id: session_id.to_owned(),
            next_seq,
            include_assistant,
        }))
    }
}

/// One live logical stream's live-tail subscription.
///
/// `Follow` continues from one session's durable events; `Control` receives the
/// host-wide projection stream (dsh `SessionControlController`, which has no
/// single session); `AttachWait` holds one foreground question wait's claim
/// until it settles (dsh `TimedQuestionWait.attach`); `Adapter` drains a
/// process-local generator through the adapter's poll face (the W4-a
/// workspace.follow judgment).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subscription {
    /// A `session.follow` tail (durable events for one session).
    Follow(Follow),
    /// A `session.control` tail (host-wide projection replacements, filtered
    /// per frame against the opener's principal).
    Control,
    /// A `userQuestions.attachWait` claim (the agent and call the wait is
    /// keyed by; the stream ends when the wait settles).
    AttachWait {
        /// The agent (session id) whose foreground wait the claim holds.
        agent_id: String,
        /// The tool-call identity the wait is keyed by.
        call_id: String,
    },
    /// A W4-a adapter tail (the W4-a ruling): the opening frames answered
    /// at open, the increments drain through `webApi#stream-poll` at the
    /// carrier's poll rhythm. `cursor` is the watermark the next poll
    /// resumes from.
    Adapter {
        /// The opaque stream identity the adapter's poll keys on.
        stream_id: String,
        /// The watermark the next poll resumes from.
        cursor: u64,
    },
}

/// One live logical stream's downlink state.
#[derive(Debug)]
struct StreamQueue {
    queue: VecDeque<String>,
    /// Set once a terminal (`end`/`error`) frame is queued: the next poll that
    /// delivers it reports the id closed.
    terminated: bool,
    subscription: Option<Subscription>,
    /// The assistant ordinal at open time; only later frames are forwarded.
    assistant_cut: u64,
    /// The opener's principal for a `Control` stream (the frame's own identity,
    /// never another stream's); `None` for a `Follow` stream, which authorizes
    /// at open time only.
    control_principal: Option<fr_wire::access::Principal>,
    /// The queued downlink bytes (the control queue's bound reads this; reset
    /// when the queue is drained).
    queue_bytes: usize,
}

/// The per-connection downlink table plus the process-local assistant folds.
#[derive(Debug, Default)]
pub struct StreamTable {
    streams: BTreeMap<String, StreamQueue>,
    folds: BTreeMap<String, AssistantFold>,
    /// The last committed seq observed per session (the `startedAfterSeq` cursor
    /// dsh reads from `agent.session.seq`).
    last_seq: BTreeMap<String, i64>,
}

impl StreamTable {
    /// A fresh table.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether a stream id currently has a queue.
    #[must_use]
    pub fn is_open(&self, stream_id: &str) -> bool {
        self.streams.contains_key(stream_id)
    }

    /// Reserves one `Control` stream with an empty queue so a projection change
    /// emitted while its baseline is computed is queued rather than lost
    /// (dsh adds its `ControlQueue` before reading the baseline). The caller then
    /// calls [`StreamTable::prepend_frames`] to put the filtered baseline ahead of
    /// any change already queued, closing the open-time gap.
    pub fn reserve_control(
        &mut self,
        stream_id: &str,
        control_principal: fr_wire::access::Principal,
    ) {
        self.streams.insert(
            stream_id.to_owned(),
            StreamQueue {
                queue: VecDeque::new(),
                terminated: false,
                subscription: Some(Subscription::Control),
                assistant_cut: 0,
                control_principal: Some(control_principal),
                queue_bytes: 0,
            },
        );
    }

    /// Puts the opening frames at the FRONT of a reserved control stream's queue
    /// (the baseline precedes any change queued between the reservation and now).
    /// A no-op when the stream closed in the meantime.
    pub fn prepend_frames(&mut self, stream_id: &str, frames: Vec<Value>) {
        let Some(stream) = self.streams.get_mut(stream_id) else {
            return;
        };
        let mut opening: VecDeque<String> = VecDeque::with_capacity(frames.len());
        for frame in frames {
            if let Ok(text) = frame_text(stream_id, &frame) {
                opening.push_back(text);
            }
        }
        for text in opening.into_iter().rev() {
            stream.queue_bytes += text.len();
            stream.queue.push_front(text);
        }
    }

    /// Opens one stream with its already-computed opening frames.
    ///
    /// `assistant_cut` is the session's fold ordinal at open time: only later
    /// assistant frames are forwarded (the baseline already expresses the ones up
    /// to the cut). A `subscription` of `None` means the stream has no live tail:
    /// the opening frames are followed immediately by `end`. `control_principal`
    /// is set only for a `Control` stream (its frames are filtered per opener).
    pub fn open(
        &mut self,
        stream_id: &str,
        frames: Vec<Value>,
        subscription: Option<Subscription>,
        assistant_cut: u64,
        control_principal: Option<fr_wire::access::Principal>,
    ) {
        let mut queue: VecDeque<String> = VecDeque::with_capacity(frames.len() + 1);
        let mut queue_bytes = 0_usize;
        for frame in frames {
            if let Ok(text) = frame_text(stream_id, &frame) {
                queue_bytes += text.len();
                queue.push_back(text);
            }
        }
        let terminated = subscription.is_none();
        if terminated {
            let end = end_text(stream_id);
            queue_bytes += end.len();
            queue.push_back(end);
        }
        self.streams.insert(
            stream_id.to_owned(),
            StreamQueue {
                queue,
                terminated,
                subscription,
                assistant_cut,
                control_principal,
                queue_bytes,
            },
        );
    }

    /// Ends an adapter generation normally, after every queued final frame.
    /// A domain `closed: true` is not a transport error and must never be
    /// converted into the generic "adapter poll failed" failure.
    pub fn end_adapter(&mut self, stream_id: &str) {
        if let Some(stream) = self.streams.get_mut(stream_id) {
            stream.queue.push_back(end_text(stream_id));
            stream.terminated = true;
        }
    }

    /// Fails one open stream before it starts (one terminal `error` frame, then
    /// the id is closed — dsh sends only `error`; it never appends `end`).
    pub fn fail(&mut self, stream_id: &str, code: &str, message: &str, details: Value) {
        let mut queue = VecDeque::new();
        queue.push_back(error_text(stream_id, code, message, details));
        self.streams.insert(
            stream_id.to_owned(),
            StreamQueue {
                queue,
                terminated: true,
                subscription: None,
                assistant_cut: 0,
                control_principal: None,
                queue_bytes: 0,
            },
        );
    }

    /// Drops one stream's queue (a cancel or a socket close).
    pub fn cancel(&mut self, stream_id: &str) {
        self.streams.remove(stream_id);
    }

    /// The adapter-tail claims among the polled ids (the stream id and
    /// cursor each poll resumes from, read outside the gateway lock).
    #[must_use]
    pub fn adapter_claims(&self, ids: &[String]) -> Vec<(String, String, u64)> {
        ids.iter()
            .filter_map(|id| {
                let stream = self.streams.get(id)?;
                match stream.subscription.as_ref()? {
                    Subscription::Adapter { stream_id, cursor } => {
                        Some((id.clone(), stream_id.clone(), *cursor))
                    }
                    _ => None,
                }
            })
            .collect()
    }

    /// The frame texts one adapter poll just fetched, ready to append
    /// to this poll's reply (the queue side has already stored them and
    /// advanced the cursor; this returns their wire form).
    #[must_use]
    pub fn adapter_poll_frames(&mut self, stream_id: &str) -> Option<Vec<String>> {
        // The frames were queued by `queue_adapter_frames` in this same
        // tick; drain them straight back out so the reply carries them.
        let stream = self.streams.get_mut(stream_id)?;
        Some(stream.queue.drain(..).collect())
    }

    /// Whether one stream id carries an `Adapter` subscription (the
    /// gateway's uplink routing probe; a plain mux stream never does).
    #[must_use]
    pub fn is_adapter_stream(&self, stream_id: &str) -> bool {
        self.streams
            .get(stream_id)
            .is_some_and(|stream| matches!(stream.subscription, Some(Subscription::Adapter { .. })))
    }

    /// The adapter-tail stream id one mux stream's uplink deposits address
    /// (the domain's own `term-attach-…` identity, which the uplink face
    /// validates against) — `None` for a plain mux stream or an unknown id.
    #[must_use]
    pub fn adapter_tail_stream_id(&self, stream_id: &str) -> Option<String> {
        self.streams
            .get(stream_id)
            .and_then(|stream| match stream.subscription.as_ref()? {
                Subscription::Adapter { stream_id, .. } => Some(stream_id.clone()),
                _ => None,
            })
    }

    /// Queues one adapter poll's frames and advances the cursor. The
    /// generation has no natural end (`closed: false` in the reply), so
    /// no terminal frame rides here — the carrier cancels the stream.
    pub fn queue_adapter_frames(&mut self, stream_id: &str, frames: Vec<Value>, cursor: u64) {
        let Some(stream) = self.streams.get_mut(stream_id) else {
            return;
        };
        let Some(subscription) = stream.subscription.as_mut() else {
            return;
        };
        let Subscription::Adapter { cursor: slot, .. } = subscription else {
            return;
        };
        // A stale poll reply (a later poll already advanced the
        // cursor past this reply's watermark): drop the frames, keep
        // the newer cursor.
        if cursor <= *slot {
            return;
        }
        for frame in frames {
            if let Ok(text) = frame_text(stream_id, &frame) {
                stream.queue_bytes += text.len();
                stream.queue.push_back(text);
            }
        }
        *slot = cursor;
    }

    /// The attach-wait claims among the polled ids (the agent/call the
    /// settled fact is read against, outside the gateway lock).
    #[must_use]
    pub fn attach_wait_claims(&self, ids: &[String]) -> Vec<(String, String, String)> {
        ids.iter()
            .filter_map(|id| {
                let stream = self.streams.get(id)?;
                match stream.subscription.as_ref()? {
                    Subscription::AttachWait { agent_id, call_id } => {
                        Some((id.clone(), agent_id.clone(), call_id.clone()))
                    }
                    _ => None,
                }
            })
            .collect()
    }

    /// Ends one settled attach-wait claim: queues the terminal `end` and
    /// marks the stream terminated. The claim releases; the poll AFTER this
    /// one delivers the end frame and reports the id closed (the W2-c
    /// contract: `closed` rides the poll that delivered the terminal frame —
    /// the carrier stops polling a closed id, so reporting both in the same
    /// poll would orphan the end frame). Answers whether the stream actually
    /// finished (a cancelled stream is a no-op).
    pub fn finish_attach_wait(&mut self, stream_id: &str) -> bool {
        let Some(stream) = self.streams.get_mut(stream_id) else {
            return false;
        };
        if !matches!(stream.subscription, Some(Subscription::AttachWait { .. }))
            || stream.terminated
        {
            return false;
        }
        stream.terminated = true;
        let end = end_text(stream_id);
        stream.queue_bytes += end.len();
        stream.queue.push_back(end);
        true
    }

    /// Drains the given ids' queues, answering the frames in enqueue order and
    /// the ids that just terminated.
    #[must_use]
    pub fn poll(&mut self, ids: &[String]) -> PollOutcome {
        let mut downlinks = Vec::new();
        let mut closed = Vec::new();
        for id in ids {
            let Some(stream) = self.streams.get_mut(id) else {
                continue;
            };
            while let Some(frame) = stream.queue.pop_front() {
                downlinks.push(frame);
            }
            stream.queue_bytes = 0;
            if stream.terminated {
                closed.push(id.clone());
            }
        }
        for id in &closed {
            self.streams.remove(id);
        }
        PollOutcome { downlinks, closed }
    }

    /// Queues one durable event for every follower of its session, enforcing seq
    /// continuity per follower. A gap terminates that follower with a
    /// `gateway/internal` error; a replayed event below the cursor is dropped.
    pub fn deliver_event(&mut self, session_id: &str, event: &Value) {
        let Some(seq) = event.get("seq").and_then(Value::as_i64) else {
            return;
        };
        // The committed cursor advances whether or not a follower is open: the
        // assistant fold's `startedAfterSeq` reads it (dsh `agent.session.seq`).
        self.last_seq
            .entry(session_id.to_owned())
            .and_modify(|current| *current = (*current).max(seq))
            .or_insert(seq);
        let mut failures: Vec<(String, i64)> = Vec::new();
        for (id, stream) in &mut self.streams {
            let Some(Subscription::Follow(follow)) = stream.subscription.as_ref() else {
                continue;
            };
            if follow.session_id != session_id {
                continue;
            }
            if seq < follow.next_seq {
                continue;
            }
            if seq > follow.next_seq {
                failures.push((id.clone(), follow.next_seq));
                continue;
            }
            let frame = json!({ "type": "event", "event": event });
            if let Ok(text) = frame_text(id, &frame) {
                stream.queue.push_back(text);
            }
            if let Some(Subscription::Follow(follow)) = stream.subscription.as_mut() {
                follow.next_seq += 1;
            }
        }
        for (id, expected) in failures {
            let message = format!("session event stream skipped seq {expected}");
            let text = error_text(
                &id,
                "gateway/internal",
                &message,
                json!({ "sessionId": session_id }),
            );
            if let Some(stream) = self.streams.get_mut(&id) {
                // dsh sends only the `error` frame for a failed stream (no trailing
                // `end`); the carrier drops the id when the poll reports it closed.
                stream.queue.push_back(text);
                stream.terminated = true;
            }
        }
    }

    /// Replays the events a `session/created` carries for its followers (dsh
    /// `snapshotEvents(snapshotCursor + 1)`).
    pub fn deliver_created(&mut self, session_id: &str, suffix: &[Value]) {
        let mut ordered: Vec<&Value> = suffix
            .iter()
            .filter(|event| event.get("seq").and_then(Value::as_i64).is_some())
            .collect();
        ordered.sort_by_key(|event| event.get("seq").and_then(Value::as_i64).unwrap_or_default());
        for event in ordered {
            self.deliver_event(session_id, event);
        }
    }

    /// Ends every follower of one disposed session (and drops its fold).
    pub fn dispose_session(&mut self, session_id: &str) {
        self.folds.remove(session_id);
        self.last_seq.remove(session_id);
        let ids: Vec<String> = self
            .streams
            .iter()
            .filter(|(_, stream)| {
                stream.subscription.as_ref().is_some_and(|subscription| {
                    matches!(subscription, Subscription::Follow(follow) if follow.session_id == session_id)
                })
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            if let Some(stream) = self.streams.get_mut(&id) {
                stream.queue.push_back(end_text(&id));
                stream.terminated = true;
            }
        }
    }

    /// Folds one assistant batch and forwards each frame past its opening cut to
    /// the followers that opted in.
    ///
    /// `cursor` is the session's last committed seq at observation (the
    /// `startedAfterSeq` of a `start`).
    pub fn accept_assistant(&mut self, session_id: &str, frames: &[Value], cursor: i64) {
        for frame in frames {
            let ordinal = {
                let fold = self.folds.entry(session_id.to_owned()).or_default();
                fold.accept(frame, cursor)
            };
            let wire = wire_assistant_frame(frame, cursor);
            for (id, stream) in &mut self.streams {
                let Some(Subscription::Follow(follow)) = stream.subscription.as_ref() else {
                    continue;
                };
                if follow.session_id != session_id || !follow.include_assistant {
                    continue;
                }
                if ordinal <= stream.assistant_cut {
                    continue;
                }
                let Some(wire) = wire.as_ref() else {
                    continue;
                };
                let value = json!({ "type": "assistant-stream", "frame": wire });
                if let Ok(text) = frame_text(id, &value) {
                    stream.queue.push_back(text);
                }
            }
        }
    }

    /// The fold snapshot for one session (`{revision}` plus `activeAttempt` while
    /// an attempt is live).
    #[must_use]
    pub fn assistant_snapshot(&self, session_id: &str) -> Value {
        self.folds
            .get(session_id)
            .map_or_else(|| json!({ "revision": 0 }), AssistantFold::snapshot)
    }

    /// One session's current fold ordinal (the opening cut for a follower).
    #[must_use]
    pub fn assistant_ordinal(&self, session_id: &str) -> u64 {
        self.folds.get(session_id).map_or(0, AssistantFold::ordinal)
    }

    /// One session's last committed seq (`-1` before any event is seen).
    #[must_use]
    pub fn last_seq(&self, session_id: &str) -> i64 {
        self.last_seq.get(session_id).copied().unwrap_or(-1)
    }

    /// Snapshots the open `Control` streams as `(streamId, openerPrincipal)`, so
    /// the caller can decide each stream's access for one session **outside** the
    /// gateway lock (the access decision is an outbound `require`).
    #[must_use]
    pub fn control_streams(&self) -> Vec<(String, fr_wire::access::Principal)> {
        self.streams
            .iter()
            .filter_map(|(id, stream)| {
                matches!(stream.subscription, Some(Subscription::Control))
                    .then(|| {
                        stream
                            .control_principal
                            .clone()
                            .map(|principal| (id.clone(), principal))
                    })
                    .flatten()
            })
            .collect()
    }

    /// Queues one frame onto the named control streams (the caller already
    /// filtered them by access). Each entry carries the opener principal the
    /// access decision was made for; a stream whose id was reused under a
    /// different principal between the snapshot and here is skipped (it never
    /// receives a frame authorized for the earlier opener), as is an id that
    /// closed.
    ///
    /// A control stream's queue is bounded by [`CONTROL_QUEUE_CAP_BYTES`]; a
    /// consumer that stops draining is terminated with `end` rather than growing
    /// the process's memory without limit (host-wide frames keep arriving).
    pub fn push_control(
        &mut self,
        authorized: &[(String, fr_wire::access::Principal)],
        frame: &Value,
    ) {
        for (id, principal) in authorized {
            let Some(stream) = self.streams.get_mut(id) else {
                continue;
            };
            if !matches!(stream.subscription, Some(Subscription::Control))
                || stream.control_principal.as_ref() != Some(principal)
            {
                continue;
            }
            let Ok(text) = frame_text(id, frame) else {
                continue;
            };
            if stream.queue_bytes + text.len() > CONTROL_QUEUE_CAP_BYTES {
                // A slow (or stalled) consumer: stop buffering and end the stream
                // instead of letting the queue grow unbounded.
                stream.queue.push_back(end_text(id));
                stream.terminated = true;
                stream.queue_bytes = 0;
                continue;
            }
            stream.queue_bytes += text.len();
            stream.queue.push_back(text);
        }
    }
}

/// The control downlink queue cap (the mux inbox budget): a stalled consumer is
/// ended, never allowed to grow the process's memory without bound.
pub const CONTROL_QUEUE_CAP_BYTES: usize = crate::mux::DEFAULT_STREAM_INBOX_BYTES;

/// One live assistant attempt's folded state.
#[derive(Debug, Clone)]
struct ActiveAttempt {
    attempt_id: Value,
    started_after_seq: i64,
    turn: Value,
    step: Value,
    next_index: u64,
    stream: Vec<Value>,
}

/// The process-local assistant fold for one session (dsh
/// `SessionAssistantStreamAccumulator`).
#[derive(Debug, Default)]
struct AssistantFold {
    revision: i64,
    active: Option<ActiveAttempt>,
    ordinal: u64,
}

impl AssistantFold {
    /// The process-wide monotone ordinal of accepted frames.
    const fn ordinal(&self) -> u64 {
        self.ordinal
    }

    /// Folds one frame and answers its monotonically increasing ordinal.
    fn accept(&mut self, frame: &Value, cursor: i64) -> u64 {
        self.ordinal += 1;
        let kind = frame
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let revision = frame.get("revision").and_then(Value::as_i64).unwrap_or(0);
        // A fresh lifecycle (`start` at revision 1) after any other revision
        // restarts the fold (dsh `accept`).
        if kind == "start" && revision == 1 && self.revision != 0 {
            self.active = None;
            self.revision = 0;
        }
        if revision != self.revision + 1 {
            self.active = None;
            self.revision = revision;
            return self.ordinal;
        }
        self.revision = revision;
        match kind {
            "start" => {
                self.active = Some(ActiveAttempt {
                    attempt_id: frame.get("attemptId").cloned().unwrap_or(Value::Null),
                    started_after_seq: cursor,
                    turn: frame.get("turn").cloned().unwrap_or(Value::Null),
                    step: frame.get("step").cloned().unwrap_or(Value::Null),
                    next_index: 0,
                    stream: Vec::new(),
                });
            }
            "chunk" => {
                let index = frame.get("index").and_then(Value::as_u64);
                let attempt_id = frame.get("attemptId").cloned().unwrap_or(Value::Null);
                match self.active.as_mut() {
                    Some(attempt)
                        if attempt.attempt_id == attempt_id
                            && index == Some(attempt.next_index) =>
                    {
                        attempt.stream.push(json!({
                            "time": frame.get("time").cloned().unwrap_or(Value::Null),
                            "chunk": frame.get("chunk").cloned().unwrap_or(Value::Null),
                        }));
                        attempt.next_index += 1;
                    }
                    _ => self.active = None,
                }
            }
            "end" => self.active = None,
            _ => {}
        }
        self.ordinal
    }

    /// The reconnect baseline (`{revision, activeAttempt?}`).
    fn snapshot(&self) -> Value {
        let mut value = json!({ "revision": self.revision });
        if let Some(attempt) = &self.active
            && let Some(map) = value.as_object_mut()
        {
            map.insert(
                "activeAttempt".to_owned(),
                json!({
                    "attemptId": attempt.attempt_id,
                    "startedAfterSeq": attempt.started_after_seq,
                    "turn": attempt.turn,
                    "step": attempt.step,
                    "nextIndex": attempt.next_index,
                    "stream": attempt.stream,
                }),
            );
        }
        value
    }
}

/// Maps one agent frame onto its browser wire form (dsh
/// `wireAssistantStreamFrame`: a `start` carries `startedAfterSeq`).
fn wire_assistant_frame(frame: &Value, cursor: i64) -> Option<Value> {
    let kind = frame.get("type").and_then(Value::as_str)?;
    Some(match kind {
        "start" => json!({
            "type": "start",
            "attemptId": frame.get("attemptId").cloned().unwrap_or(Value::Null),
            "revision": frame.get("revision").cloned().unwrap_or(Value::Null),
            "startedAfterSeq": cursor,
            "turn": frame.get("turn").cloned().unwrap_or(Value::Null),
            "step": frame.get("step").cloned().unwrap_or(Value::Null),
        }),
        "chunk" => json!({
            "type": "chunk",
            "attemptId": frame.get("attemptId").cloned().unwrap_or(Value::Null),
            "revision": frame.get("revision").cloned().unwrap_or(Value::Null),
            "index": frame.get("index").cloned().unwrap_or(Value::Null),
            "time": frame.get("time").cloned().unwrap_or(Value::Null),
            "chunk": frame.get("chunk").cloned().unwrap_or(Value::Null),
        }),
        "end" => json!({
            "type": "end",
            "attemptId": frame.get("attemptId").cloned().unwrap_or(Value::Null),
            "revision": frame.get("revision").cloned().unwrap_or(Value::Null),
            "index": frame.get("index").cloned().unwrap_or(Value::Null),
            "outcome": frame.get("outcome").cloned().unwrap_or(Value::Null),
        }),
        _ => return None,
    })
}

/// One mux `item` frame wrapping a stream value.
fn frame_text(stream_id: &str, value: &Value) -> Result<String, String> {
    ServerFrame::Item {
        stream_id: stream_id.to_owned(),
        value: Some(value.clone()),
    }
    .to_text()
}

/// One mux `end` frame.
fn end_text(stream_id: &str) -> String {
    ServerFrame::End {
        stream_id: stream_id.to_owned(),
    }
    .to_text()
    .unwrap_or_else(|_| format!(r#"{{"type":"end","streamId":"{stream_id}"}}"#))
}

/// One mux `error` frame.
fn error_text(stream_id: &str, code: &str, message: &str, details: Value) -> String {
    ServerFrame::Error {
        stream_id: stream_id.to_owned(),
        error: RemoteStreamFailure {
            code: code.to_owned(),
            message: message.to_owned(),
            details,
        },
    }
    .to_text()
    .unwrap_or_else(|_| {
        format!(r#"{{"type":"error","streamId":"{stream_id}","error":{{"code":"{code}"}}}}"#)
    })
}

#[cfg(test)]
mod tests;
