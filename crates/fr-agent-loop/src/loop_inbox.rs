// Rust guideline compliant 2026-10-27
//! The durable inbox face (dsh `ReactLoopInbox` port).
//!
//! Every mutation rides one `agent/inbox/spliced` append through the
//! session service, and the local fold replays the *committed* event (the
//! reply's seq is the authority), so the live path and the restore path
//! share one source of truth. Live lifecycle events (`agent/inbox/
//! inserted`, `agent/inbox/discarded`, `agent/inbox/claimed`) publish
//! through the agent-event face; insertion events read the committed
//! event's data, never the caller's input (dsh reads `event.data.inserted`).
//!
//! Claim semantics (dsh `claim`): the complete next-step batch first,
//! then — when the boundary consumes a queued turn — at most one
//! next-turn message; the combined batch is reported in that order.

use std::error::Error;
use std::fmt;
use std::sync::Arc;

use fr_wire::event::SessionEventData;
use fr_wire::ids::MessageId;
use fr_wire::message::Message;

use crate::agent_events::{AgentEvents, InboxClaimedPayload, InboxMessagePayload};
use crate::inbox::{
    InboxFoldError, InboxSplice, InboxSpliceError, InboxState, InboxTarget, fold_inbox, plan_splice,
};
use crate::session_client::{SessionClient, SessionClientError};

/// The durable inbox mutation event type.
pub const EVENT_INBOX_SPLICED: &str = "agent/inbox/spliced";

/// The atomic move reply: the removal and insertion, both already committed.
#[derive(serde::Deserialize)]
struct SteerReply {
    events: Vec<fr_wire::event::SessionEvent>,
}

/// One failed inbox mutation.
#[derive(Debug)]
pub enum InboxError {
    /// The splice would duplicate a pending id.
    Plan(InboxSpliceError),
    /// The committed event failed validation on replay.
    Fold(InboxFoldError),
    /// The session service rejected the append.
    Session(SessionClientError),
    /// The committed event's data is not the splice payload shape.
    SpliceDecode(String),
}

impl fmt::Display for InboxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Plan(error) => write!(f, "{error}"),
            Self::Fold(error) => write!(f, "{error}"),
            Self::Session(error) => write!(f, "{error}"),
            Self::SpliceDecode(text) => write!(f, "{text}"),
        }
    }
}

impl Error for InboxError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Plan(error) => Some(error),
            Self::Fold(error) => Some(error),
            Self::Session(error) => Some(error),
            Self::SpliceDecode(_) => None,
        }
    }
}

/// One session's durable inbox over the session service.
#[derive(Debug)]
pub struct LoopInbox {
    client: SessionClient,
    events: Arc<AgentEvents>,
    state: InboxState,
    /// The shared pending-inbox counter the query face folds: published
    /// after every committed splice (insert minus removal) so the whenIdle
    /// fence sees inbox work that no mailbox command covers (the driver
    /// wiring attaches the session mailbox's cell at setup).
    pending_sink: Option<Arc<std::sync::atomic::AtomicUsize>>,
    /// The last committed splice's log seq (the Q4B `agent/error` seq
    /// fact's second in-thread writer: the driver's commit counter and
    /// the inbox splices interleave on one thread, and the emission-time
    /// log tail is the max of both).
    last_seq: u64,
}

impl LoopInbox {
    /// Builds the inbox over the session client and event face.
    #[must_use]
    pub fn new(client: SessionClient, events: Arc<AgentEvents>) -> Self {
        Self {
            client,
            events,
            state: InboxState::default(),
            pending_sink: None,
            last_seq: 0,
        }
    }

    /// Restores the inbox by folding the committed event log (dsh restores
    /// through the same projection the live mutations write). The fold is
    /// silent: restore emits no lifecycle events.
    ///
    /// # Errors
    ///
    /// Returns the first splice payload or fold failure in the log.
    pub fn restored(
        client: SessionClient,
        events: Arc<AgentEvents>,
        log: &[fr_wire::event::SessionEvent],
    ) -> Result<Self, InboxError> {
        let mut state = InboxState::default();
        let mut last_seq = 0;
        for event in log {
            last_seq = last_seq.max(event.seq.get());
            if event.event_type() != EVENT_INBOX_SPLICED {
                continue;
            }
            let committed = committed_splice(event).map_err(InboxError::SpliceDecode)?;
            state = fold_inbox(&state, event.seq.get(), &committed).map_err(InboxError::Fold)?;
        }
        Ok(Self {
            client,
            events,
            state,
            pending_sink: None,
            last_seq,
        })
    }

    /// The last committed splice's log seq (the `agent/error` seq fact's
    /// inbox half; 0 before any splice).
    #[must_use]
    pub const fn last_seq(&self) -> u64 {
        self.last_seq
    }

    /// The bound session id.
    #[must_use]
    pub fn session_id(&self) -> &str {
        self.client.session_id()
    }

    /// The current fold state.
    #[must_use]
    pub const fn state(&self) -> &InboxState {
        &self.state
    }

    /// Whether either queue holds pending input.
    #[must_use]
    pub const fn has_pending(&self) -> bool {
        !self.state.next_turn.is_empty() || !self.state.next_step.is_empty()
    }

    /// Attaches the shared pending-inbox counter the query face folds:
    /// the loop driver wires its session mailbox's cell at setup, and the
    /// counter tracks every committed splice's insert-minus-removal total
    /// (the whenIdle fence must see inbox work no mailbox command covers).
    pub fn set_pending_sink(&mut self, sink: Arc<std::sync::atomic::AtomicUsize>) {
        self.pending_sink = Some(sink);
        self.publish_pending();
    }

    /// Publishes the freshly committed fold and its identity wire view in
    /// owner-thread order. There is no cross-plugin read or listener reentry.
    fn publish_projection(&self, seq: u64) -> Result<(), InboxError> {
        let payload = serde_json::json!({
            "id": self.session_id(), "key": crate::inbox::PROJECTION_KEY,
            "state": self.state, "view": self.state, "seq": seq,
        });
        let request = serde_json::to_vec(&payload).map_err(|error| {
            InboxError::SpliceDecode(format!("inbox projection request encode: {error}"))
        })?;
        self.client
            .outbound()
            .require(
                fr_wire::services::session_projections::SERVICE_NAME,
                fr_wire::services::session_projections::METHOD_UPDATE,
                &request,
            )
            .map_err(|error| {
                InboxError::SpliceDecode(format!("inbox projection publish failed: {error}"))
            })?;
        Ok(())
    }

    /// Republishes the total pending count after a committed mutation.
    fn publish_pending(&self) {
        let pending = self.state.next_turn.len() + self.state.next_step.len();
        if let Some(sink) = &self.pending_sink {
            sink.store(pending, std::sync::atomic::Ordering::Release);
        }
    }

    /// The pending next-step batch.
    #[must_use]
    pub fn next_step(&self) -> &[Message] {
        &self.state.next_step
    }

    /// The pending next-turn queue.
    #[must_use]
    pub fn next_turn(&self) -> &[Message] {
        &self.state.next_turn
    }

    /// Durably cancels all pending input, clearing next-step before
    /// next-turn (dsh `clear`).
    ///
    /// # Errors
    ///
    /// Returns the first splice failure.
    pub fn clear(&mut self) -> Result<(), InboxError> {
        let step_len = queue_len(self, InboxTarget::NextStep);
        self.splice(InboxTarget::NextStep, 0, step_len, Vec::new())?;
        let turn_len = queue_len(self, InboxTarget::NextTurn);
        self.splice(InboxTarget::NextTurn, 0, turn_len, Vec::new())?;
        Ok(())
    }

    /// Removes and returns the batch proposed for one step boundary: the
    /// complete next-step queue, then at most one next-turn message when
    /// the boundary consumes a queued turn (dsh `claim`).
    ///
    /// # Errors
    ///
    /// Returns the first splice failure.
    pub fn claim(&mut self, target: InboxTarget, turn: u64) -> Result<Vec<Message>, InboxError> {
        let step_len = queue_len(self, InboxTarget::NextStep);
        let mut claimed = self.mutate(InboxTarget::NextStep, 0, step_len, Vec::new(), false)?;
        if target == InboxTarget::NextTurn {
            claimed.extend(self.mutate(InboxTarget::NextTurn, 0, 1, Vec::new(), false)?);
        }
        for message in &claimed {
            self.events.emit_inbox_claimed(&InboxClaimedPayload {
                session_id: self.client.session_id().to_owned(),
                message: message.clone(),
                turn,
            });
        }
        Ok(claimed)
    }

    /// Inserts one message at the head of a pending list (dsh `prepend`).
    ///
    /// # Errors
    ///
    /// Returns the splice failure.
    pub fn prepend(&mut self, target: InboxTarget, message: Message) -> Result<(), InboxError> {
        self.splice(target, 0, 0, vec![message])?;
        Ok(())
    }

    /// Replaces one pending message in place, searching next-turn before
    /// next-step (dsh `replace`); returns whether the id was still
    /// pending.
    ///
    /// # Errors
    ///
    /// Returns the splice failure.
    pub fn replace(
        &mut self,
        message_id: &MessageId,
        new_message: Message,
    ) -> Result<bool, InboxError> {
        match self.locate(message_id) {
            Some((target, index)) => {
                self.splice(target, index, 1, vec![new_message])?;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// Removes one pending message, searching next-turn before next-step
    /// (dsh `remove`); returns whether the id was still pending.
    ///
    /// # Errors
    ///
    /// Returns the splice failure.
    pub fn remove(&mut self, message_id: &MessageId) -> Result<bool, InboxError> {
        match self.locate(message_id) {
            Some((target, index)) => {
                self.splice(target, index, 1, Vec::new())?;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// Whether one message id is still pending in either queue (the dsh
    /// `nextStep`/`nextTurn` duplicate guard).
    #[must_use]
    pub fn contains(&self, message_id: &MessageId) -> bool {
        self.locate(message_id).is_some()
    }

    /// Where one id pends, next-turn first (dsh `locate`).
    fn locate(&self, message_id: &MessageId) -> Option<(InboxTarget, i64)> {
        for (target, list) in [
            (InboxTarget::NextTurn, &self.state.next_turn),
            (InboxTarget::NextStep, &self.state.next_step),
        ] {
            if let Some(index) = list
                .iter()
                .position(|message| crate::inbox::message_id(message) == Some(message_id))
            {
                let index = i64::try_from(index)
                    .expect("an in-memory list length fits i64 on every supported target");
                return Some((target, index));
            }
        }
        None
    }

    /// Applies standard splice semantics: the removed messages are
    /// discarded and stamped `outcome: "canceled"` (dsh `splice` =
    /// `mutate(..., true)`). EVERY queue mutation routes through here —
    /// inserts (`i64::MAX, 0`), `clear`'s drain, `remove`, `replace` — so
    /// `outcome: "canceled"` means "this splice deleted ≥1 queued
    /// message", not "the user canceled". Callers that keep the removed
    /// payloads (claim) call `mutate(.., false)` directly.
    ///
    /// Deletes with `discard_removed = false` — claim's queue-drain and
    /// the pre-step consumed-claims — stamp NO outcome, so a
    /// `outcome: "canceled"` splice observable downstream is precisely a
    /// discard-shaped deletion (the cancel drain is the only
    /// `discard_removed` producer with deletes today, and headless never
    /// cancels). The headless runner's idle gate reads this exact
    /// distinction: a canceled splice drains queued work without a turn
    /// following, so it must clear the pending flag.
    ///
    /// # Errors
    ///
    /// Returns the splice failure.
    pub fn splice(
        &mut self,
        target: InboxTarget,
        start: i64,
        delete_count: i64,
        inserted: Vec<Message>,
    ) -> Result<Vec<Message>, InboxError> {
        self.mutate(target, start, delete_count, inserted, true)
    }

    /// Atomically moves one row via the persistence owner's single append.
    /// Both durable events return before the fold or any view changes.
    /// # Errors
    /// Returns the owning session's splice validation or transport failure.
    pub fn steer(
        &mut self,
        item_id: &MessageId,
        message: &Message,
    ) -> Result<Vec<fr_wire::event::SessionEvent>, InboxError> {
        let request = serde_json::to_vec(&serde_json::json!({
            "id": self.session_id(), "type": "agent/inbox/spliced", "itemId": item_id,
            "message": message,
        }))
        .map_err(|error| InboxError::SpliceDecode(error.to_string()))?;
        let reply = self
            .client
            .outbound()
            .require(
                fr_wire::services::session_persistence::SERVICE_NAME,
                fr_wire::services::session_persistence::METHOD_SESSION_APPEND,
                &request,
            )
            .map_err(|error| InboxError::Session(SessionClientError::Transport(error)))?;
        let reply: SteerReply = serde_json::from_slice(&reply)
            .map_err(|error| InboxError::SpliceDecode(error.to_string()))?;
        Ok(reply.events)
    }

    /// Folds an already-committed batch, publishes once, and emits its
    /// lifecycle edges in event order. A steer carries no discarded flags.
    ///
    /// # Errors
    /// Returns the first splice decode, fold or projection-publishing failure.
    pub fn apply_committed(
        &mut self,
        events: &[fr_wire::event::SessionEvent],
    ) -> Result<(), InboxError> {
        let Some(last) = events.last() else {
            return Ok(());
        };
        for event in events {
            let committed = committed_splice(event).map_err(InboxError::SpliceDecode)?;
            self.last_seq = self.last_seq.max(event.seq.get());
            let before = self.state.clone();
            self.state =
                fold_inbox(&self.state, event.seq.get(), &committed).map_err(InboxError::Fold)?;
            if events.len() == 2 && committed.removed_count.is_some() {
                if committed.removed_count != Some(1) {
                    return Err(InboxError::SpliceDecode(
                        "atomic steer must move exactly one message".to_owned(),
                    ));
                }
                let start = usize::try_from(committed.start)
                    .map_err(|error| InboxError::SpliceDecode(error.to_string()))?;
                let message = before
                    .list(committed.target)
                    .get(start)
                    .cloned()
                    .ok_or_else(|| {
                        InboxError::SpliceDecode("atomic steer removed no message".to_owned())
                    })?;
                self.events.emit_inbox_discarded(&InboxMessagePayload {
                    session_id: self.client.session_id().to_owned(),
                    target: committed.target,
                    message,
                });
            }
            for message in &committed.inserted {
                self.events.emit_inbox_inserted(&InboxMessagePayload {
                    session_id: self.client.session_id().to_owned(),
                    target: committed.target,
                    message: message.clone(),
                });
            }
        }
        self.publish_projection(last.seq.get())?;
        self.publish_pending();
        Ok(())
    }

    /// Commits one normalized mutation and publishes its live events (dsh
    /// `mutate`): plan, append, fold the committed event, emit.
    ///
    /// # Errors
    ///
    /// Returns the planning, transport, or fold failure.
    fn mutate(
        &mut self,
        target: InboxTarget,
        start: i64,
        delete_count: i64,
        inserted: Vec<Message>,
        discard_removed: bool,
    ) -> Result<Vec<Message>, InboxError> {
        let Some((payload, removed)) = plan_splice(
            &self.state,
            target,
            start,
            delete_count,
            inserted,
            discard_removed,
        )
        .map_err(InboxError::Plan)?
        else {
            return Ok(Vec::new());
        };
        let data = serde_json::to_value(&payload)
            .map_err(|error| InboxError::SpliceDecode(error.to_string()))?;
        let event = self
            .client
            .append(EVENT_INBOX_SPLICED, &data, None, None)
            .map_err(InboxError::Session)?;
        self.last_seq = self.last_seq.max(event.seq.get());
        let committed = committed_splice(&event).map_err(InboxError::SpliceDecode)?;
        self.state =
            fold_inbox(&self.state, event.seq.get(), &committed).map_err(InboxError::Fold)?;
        self.publish_projection(event.seq.get())?;
        self.publish_pending();
        if discard_removed {
            for message in &removed {
                self.events.emit_inbox_discarded(&InboxMessagePayload {
                    session_id: self.client.session_id().to_owned(),
                    target,
                    message: message.clone(),
                });
            }
        }
        for message in &committed.inserted {
            self.events.emit_inbox_inserted(&InboxMessagePayload {
                session_id: self.client.session_id().to_owned(),
                target,
                message: message.clone(),
            });
        }
        Ok(removed)
    }
}

/// One queue's length in the splice argument domain.
fn queue_len(inbox: &LoopInbox, target: InboxTarget) -> i64 {
    i64::try_from(inbox.state().list(target).len())
        .expect("an in-memory list length fits i64 on every supported target")
}

/// Reads the committed splice payload back out of the appended event (the
/// insert events read the log, not the caller's input).
pub(crate) fn committed_splice(
    event: &fr_wire::event::SessionEvent,
) -> Result<InboxSplice, String> {
    let SessionEventData::Unknown(unknown) = &event.data else {
        return Err(format!(
            "inbox splice event \"{}\" carries typed {} data",
            EVENT_INBOX_SPLICED,
            event.event_type()
        ));
    };
    if unknown.type_name != EVENT_INBOX_SPLICED {
        return Err(format!(
            "inbox splice event carries type \"{}\"",
            unknown.type_name
        ));
    }
    serde_json::from_value(serde_json::Value::Object(unknown.data.clone()))
        .map_err(|error| format!("inbox splice event data is invalid: {error}"))
}

#[cfg(test)]
mod tests {
    use super::{InboxError, LoopInbox};
    use crate::agent_events::AgentEvents;
    use crate::inbox::InboxTarget;
    use crate::outbound::Outbound;
    use crate::session_client::SessionClient;
    use dougong_abi::{HostExports, STATUS_OK};
    use fr_wire::message::Message;
    use std::ffi::c_void;
    use std::sync::{Arc, Mutex};

    /// A fake session provider over the documented append contract; it
    /// assigns seq/time and folds nothing (the fold under test is the
    /// inbox's own).
    struct FakeSession {
        next_seq: u64,
        requests: Vec<(u32, serde_json::Value)>,
    }

    unsafe extern "C" fn serving_require(
        host: *mut c_void,
        _service: *const u8,
        _service_len: usize,
        method: u32,
        in_data: *const u8,
        in_len: usize,
        out_buf: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the vtable contract passes a valid readable handle.
        let fake = unsafe { &mut *(host.cast::<FakeSession>()) };
        // SAFETY: `in_data` is valid for `in_len` readable bytes for this
        // call.
        let payload: serde_json::Value =
            serde_json::from_slice(unsafe { fr_host_link::read_host_slice(in_data, in_len) })
                .expect("request is JSON");
        fake.requests.push((method, payload.clone()));
        if method == fr_wire::services::session_persistence::METHOD_SESSION_APPEND
            && payload.get("itemId").is_some()
        {
            let seq = fake.next_seq;
            fake.next_seq += 2;
            let reply = serde_json::json!({"events": [
                {"type": "agent/inbox/spliced", "seq": seq, "time": 1,
                    "data": {"target": "next-turn", "start": 0, "removedCount": 1, "inserted": []}},
                {"type": "agent/inbox/spliced", "seq": seq + 1, "time": 1,
                    "data": {"target": "next-step", "start": 0, "inserted": [payload["message"]]}},
            ]});
            let bytes = serde_json::to_vec(&reply).expect("steering fake reply");
            // SAFETY: the vtable contract specifies the caller's out buffer.
            return if unsafe { dougong_abi::write_out(&bytes, out_buf, cap, out_len) } {
                dougong_abi::STATUS_OK
            } else {
                dougong_abi::STATUS_CAPACITY
            };
        }
        let reply = if method == fr_wire::services::session_projections::METHOD_UPDATE {
            serde_json::Value::Null
        } else {
            let seq = fake.next_seq;
            fake.next_seq += 1;
            serde_json::json!({
                "event": {
                    "type": payload["type"],
                    "seq": seq,
                    "time": 1_700_000_000_000_i64,
                    "data": payload["data"],
                }
            })
        };
        let bytes = serde_json::to_vec(&reply).expect("reply serializes");
        // SAFETY: the vtable contract guarantees the caller-owned buffer.
        let written = unsafe { dougong_abi::write_out(&bytes, out_buf, cap, out_len) };
        if written {
            STATUS_OK
        } else {
            dougong_abi::STATUS_CAPACITY
        }
    }

    unsafe extern "C" fn quiet_emit(
        _host: *mut c_void,
        _event: *const u8,
        _event_len: usize,
        _payload: *const u8,
        _payload_len: usize,
    ) -> i32 {
        STATUS_OK
    }

    struct Harness {
        inbox: LoopInbox,
        inserted: Arc<Mutex<Vec<String>>>,
        discarded: Arc<Mutex<Vec<String>>>,
        claimed: Arc<Mutex<Vec<(String, u64)>>>,
        fake: *mut FakeSession,
    }

    impl Drop for Harness {
        fn drop(&mut self) {
            // SAFETY: the inbox's requires returned synchronously; the box
            // is reclaimed exactly once.
            drop(unsafe { Box::from_raw(self.fake) });
        }
    }

    /// The stable identity of one known-shape message (fixture messages
    /// are always known-shape).
    fn message_id(message: &Message) -> String {
        match message {
            Message::Known(known) => known.id().as_str().to_owned(),
            Message::Other(_) => panic!("fixture messages are known-shape"),
        }
    }

    fn user_message(id: &str) -> Message {
        serde_json::from_value(serde_json::json!({
            "role": "user",
            "id": id,
            "content": [{ "type": "text", "text": "task text" }],
            "source": { "kind": "user" },
        }))
        .expect("fixture message")
    }

    fn harness() -> Harness {
        let fake = Box::into_raw(Box::new(FakeSession {
            next_seq: 1,
            requests: Vec::new(),
        }));
        let outbound = Outbound::new(HostExports {
            grant: crate::outbound::quiet_grant,
            dispatch: crate::outbound::identity_dispatch,
            host_handle: fake.cast::<c_void>(),
            require: serving_require,
            emit: quiet_emit,
            realm_spawn: fr_wire::vtable::realm_stubs::spawn,
            realm_retire: fr_wire::vtable::realm_stubs::retire,
            realm_require: fr_wire::vtable::realm_stubs::require,
            ..fr_wire::vtable::inert_host_exports()
        });
        let mut events = AgentEvents::new(outbound, Arc::new(|_warning: &str| {}));
        let inserted = Arc::new(Mutex::new(Vec::new()));
        let discarded = Arc::new(Mutex::new(Vec::new()));
        let claimed = Arc::new(Mutex::new(Vec::new()));
        let inserted_listener = Arc::clone(&inserted);
        events.on_inbox_inserted(Box::new(move |payload| {
            inserted_listener
                .lock()
                .expect("test lock")
                .push(message_id(&payload.message));
            Ok(())
        }));
        let discarded_listener = Arc::clone(&discarded);
        events.on_inbox_discarded(Box::new(move |payload| {
            discarded_listener
                .lock()
                .expect("test lock")
                .push(message_id(&payload.message));
            Ok(())
        }));
        let claimed_listener = Arc::clone(&claimed);
        events.on_inbox_claimed(Box::new(move |payload| {
            claimed_listener
                .lock()
                .expect("test lock")
                .push((message_id(&payload.message), payload.turn));
            Ok(())
        }));
        let events = Arc::new(events);
        let client = SessionClient::new(events.outbound(), "s1");
        let inbox = LoopInbox::new(client, Arc::clone(&events));
        Harness {
            inbox,
            inserted,
            discarded,
            claimed,
            fake,
        }
    }

    #[test]
    fn splice_appends_the_durable_event_and_emits_insertions() {
        let mut harness = harness();
        let removed = harness
            .inbox
            .splice(InboxTarget::NextStep, 0, 0, vec![user_message("m1")])
            .expect("splice");
        assert_eq!(removed, []);
        assert_eq!(harness.inbox.next_step(), &[user_message("m1")]);
        assert!(harness.inbox.has_pending());
        assert_eq!(*harness.inserted.lock().expect("test lock"), ["m1"]);
        assert_eq!(
            *harness.discarded.lock().expect("test lock"),
            Vec::<String>::new()
        );
    }

    /// The pending-inbox sink publishes every committed splice's total so
    /// the whenIdle fence sees inbox work no mailbox command covers (the
    /// settlement-notice closing-message window).
    #[test]
    fn pending_sink_tracks_the_splice_total() {
        let mut harness = harness();
        let sink = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        harness.inbox.set_pending_sink(Arc::clone(&sink));
        let load = || sink.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(load(), 0);
        harness
            .inbox
            .splice(InboxTarget::NextTurn, 0, 0, vec![user_message("m1")])
            .expect("splice");
        assert_eq!(load(), 1);
        harness
            .inbox
            .splice(InboxTarget::NextStep, 0, 0, vec![user_message("m2")])
            .expect("splice");
        assert_eq!(load(), 2);
        harness
            .inbox
            .claim(InboxTarget::NextTurn, 1)
            .expect("claim");
        assert_eq!(load(), 0);
    }

    #[test]
    fn claim_takes_the_step_batch_then_one_turn_message() {
        let mut harness = harness();
        for id in ["s1", "s2"] {
            harness
                .inbox
                .splice(InboxTarget::NextStep, i64::MAX, 0, vec![user_message(id)])
                .expect("seed step queue");
        }
        harness
            .inbox
            .splice(InboxTarget::NextTurn, i64::MAX, 0, vec![user_message("t1")])
            .expect("seed turn queue");
        harness
            .inbox
            .splice(InboxTarget::NextTurn, i64::MAX, 0, vec![user_message("t2")])
            .expect("seed turn queue again");

        let claimed = harness
            .inbox
            .claim(InboxTarget::NextTurn, 1)
            .expect("claim");
        assert_eq!(
            claimed,
            [user_message("s1"), user_message("s2"), user_message("t1")]
        );
        assert_eq!(
            *harness.claimed.lock().expect("test lock"),
            [
                ("s1".to_owned(), 1_u64),
                ("s2".to_owned(), 1),
                ("t1".to_owned(), 1),
            ]
        );
        assert_eq!(harness.inbox.next_step(), []);
        assert_eq!(harness.inbox.next_turn(), &[user_message("t2")]);

        let claimed = harness
            .inbox
            .claim(InboxTarget::NextStep, 1)
            .expect("claim again");
        assert_eq!(claimed, []);
        assert_eq!(harness.inbox.next_turn(), &[user_message("t2")]);
    }

    #[test]
    fn clear_discards_step_queue_before_turn_queue() {
        let mut harness = harness();
        harness
            .inbox
            .splice(InboxTarget::NextStep, 0, 0, vec![user_message("s1")])
            .expect("seed step queue");
        harness
            .inbox
            .splice(InboxTarget::NextTurn, 0, 0, vec![user_message("t1")])
            .expect("seed turn queue");
        let requests_before = request_count(harness.fake);
        harness.inbox.clear().expect("clear");
        assert!(!harness.inbox.has_pending());
        assert_eq!(*harness.discarded.lock().expect("test lock"), ["s1", "t1"]);
        // Two durable splices in next-step/next-turn order, each followed by
        // its own fold publication to keep event-delivery free of reentry.
        assert_eq!(request_count(harness.fake) - requests_before, 4);
    }

    #[test]
    fn duplicate_ids_across_queues_refuse_the_splice() {
        let mut harness = harness();
        harness
            .inbox
            .splice(InboxTarget::NextStep, 0, 0, vec![user_message("dup")])
            .expect("seed step queue");
        let error = harness
            .inbox
            .splice(InboxTarget::NextTurn, 0, 0, vec![user_message("dup")])
            .expect_err("duplicate id refuses");
        assert!(matches!(error, InboxError::Plan(_)));
        assert!(error.to_string().contains("already pending"));
    }

    #[test]
    fn prepend_inserts_at_the_queue_head() {
        let mut harness = harness();
        harness
            .inbox
            .splice(InboxTarget::NextStep, i64::MAX, 0, vec![user_message("s1")])
            .expect("seed step queue");
        harness
            .inbox
            .prepend(InboxTarget::NextStep, user_message("head"))
            .expect("prepend");
        assert_eq!(
            harness.inbox.next_step(),
            &[user_message("head"), user_message("s1")]
        );
    }

    #[test]
    fn replace_and_remove_locate_next_turn_before_next_step() {
        let mut harness = harness();
        harness
            .inbox
            .splice(InboxTarget::NextTurn, 0, 0, vec![user_message("t1")])
            .expect("seed turn queue");
        harness
            .inbox
            .splice(InboxTarget::NextStep, 0, 0, vec![user_message("s1")])
            .expect("seed step queue");
        // Both queues would match by position; the id decides, and the
        // turn queue is searched first (dsh `locate`).
        let replaced = harness
            .inbox
            .replace(&message_id_of(&user_message("t1")), user_message("t2"))
            .expect("replace");
        assert!(replaced);
        assert_eq!(harness.inbox.next_turn(), &[user_message("t2")]);
        assert_eq!(harness.inbox.next_step(), &[user_message("s1")]);
        let removed = harness
            .inbox
            .remove(&message_id_of(&user_message("s1")))
            .expect("remove");
        assert!(removed);
        assert_eq!(harness.inbox.next_step(), []);
        let missing = harness
            .inbox
            .remove(&message_id_of(&user_message("gone")))
            .expect("remove");
        assert!(!missing);
    }

    fn message_id_of(message: &Message) -> fr_wire::ids::MessageId {
        match message {
            Message::Known(known) => known.id().clone(),
            Message::Other(_) => panic!("fixture messages are known-shape"),
        }
    }

    #[test]
    fn no_op_splices_never_touch_the_log() {
        let mut harness = harness();
        let requests_before = request_count(harness.fake);
        let removed = harness
            .inbox
            .splice(InboxTarget::NextStep, 0, 0, Vec::new())
            .expect("no-op splice");
        assert_eq!(removed, []);
        assert_eq!(request_count(harness.fake), requests_before);
    }

    #[test]
    fn every_splice_publishes_its_committed_fold_and_seq() {
        let mut harness = harness();
        harness
            .inbox
            .splice(InboxTarget::NextTurn, 0, 0, vec![user_message("m1")])
            .expect("splice");
        harness
            .inbox
            .remove(&fr_wire::ids::MessageId::new("m1"))
            .expect("remove");
        // SAFETY: harness owns this fixture for the full test.
        let requests = unsafe { &(*harness.fake).requests };
        let updates: Vec<_> = requests
            .iter()
            .filter(|(method, _)| *method == fr_wire::services::session_projections::METHOD_UPDATE)
            .collect();
        assert_eq!(updates.len(), 2);
        assert_eq!(updates[0].1["seq"], 1);
        assert_eq!(updates[0].1["state"]["next-turn"][0]["id"], "m1");
        assert_eq!(updates[0].1["view"], updates[0].1["state"]);
        assert_eq!(updates[1].1["seq"], 2);
        assert_eq!(
            updates[1].1["state"]["next-turn"]
                .as_array()
                .map_or(0, Vec::len),
            0
        );
    }

    #[test]
    fn steer_emits_discard_then_insert_and_publishes_the_final_fold_once() {
        let mut harness = harness();
        harness
            .inbox
            .splice(InboxTarget::NextTurn, 0, 0, vec![user_message("m1")])
            .expect("seed next-turn");
        let events = harness
            .inbox
            .steer(&fr_wire::ids::MessageId::new("m1"), &user_message("m1"))
            .expect("atomic steer");
        // SAFETY: harness owns the fixture through the complete test.
        let rooted = unsafe { &(*harness.fake).requests }
            .iter()
            .filter(|(method, _)| *method == fr_wire::services::session_projections::METHOD_UPDATE)
            .count();

        harness.inserted.lock().expect("test lock").clear();
        harness
            .inbox
            .apply_committed(&events)
            .expect("driver folds the committed pair");
        assert_eq!(harness.inbox.next_turn(), []);
        assert_eq!(harness.inbox.next_step(), &[user_message("m1")]);
        assert_eq!(*harness.discarded.lock().expect("test lock"), ["m1"]);
        assert_eq!(*harness.inserted.lock().expect("test lock"), ["m1"]);
        // SAFETY: harness owns the fake for the full test.
        let updates = unsafe { &(*harness.fake).requests }
            .iter()
            .filter(|(method, _)| *method == fr_wire::services::session_projections::METHOD_UPDATE)
            .count();
        assert_eq!(updates - rooted, 1);
    }

    fn request_count(fake: *mut FakeSession) -> usize {
        // SAFETY: the tests run single-threaded; the box stays live for the
        // harness's lifetime.
        unsafe { (*fake).requests.len() }
    }
}
