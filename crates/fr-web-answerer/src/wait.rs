// Rust guideline compliant 2026-11-24
//! The bounded waterfall wait (PRD 19.2 clause 58; the bounded-answerer-wait
//! pattern).
//!
//! The wait polls the gateway's `take-settled` queue from inside its own
//! answerer `call` in short slices (never holding any instance lock while
//! asleep), with three exits besides the answer: the stop latch (teardown),
//! the injected budget (tests inject millisecond ceilings), and a gateway
//! transport failure. Every non-answered exit maps the caller to a fail-closed
//! delegate — the ask continues down the answerer chain, never a fabricated
//! allow. A settlement that arrives after the waiter left is reported on
//! stderr, never silently dropped.

use std::io::Write as _;
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use fr_wire::services::typert_gateway;

/// The host link over one copied vtable: the growable `require` loop (the
/// shared artifact pattern; a local copy keeps this crate independent of any
/// other plugin's rlib surface).
#[derive(Debug)]
pub struct WireLink {
    exports: dougong_abi::HostExports,
}

// SAFETY: the ABI vtable contract allows `require` from any plugin thread,
// concurrently, with host-side panic containment; the copy stays valid until
// this activation's `teardown` returns.
unsafe impl Send for WireLink {}
// SAFETY: sharing one copy across threads only issues concurrent vtable calls,
// which the same contract explicitly allows.
unsafe impl Sync for WireLink {}

impl WireLink {
    /// Wraps a copied vtable.
    #[must_use]
    pub const fn new(exports: dougong_abi::HostExports) -> Self {
        Self { exports }
    }

    /// One `require` into the growable reply loop.
    ///
    /// # Errors
    ///
    /// The endpoint failure text (a refused or failing service).
    pub fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let mut cap = fr_wire::outbound::INITIAL_REPLY_CAPACITY;
        loop {
            let mut buffer = vec![0_u8; cap];
            let mut len = 0_usize;
            // SAFETY: caller-owned buffers per the export-table contract.
            let status = unsafe {
                (self.exports.require)(
                    self.exports.host_handle,
                    service.as_ptr(),
                    service.len(),
                    method,
                    payload.as_ptr(),
                    payload.len(),
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &raw mut len,
                )
            };
            if status == dougong_abi::STATUS_CAPACITY {
                if cap >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                    return Err(format!(
                        "{service}#{method} reply exceeds the {} byte ceiling",
                        fr_wire::outbound::MAX_REPLY_CAPACITY
                    ));
                }
                cap = cap.saturating_mul(2);
                continue;
            }
            buffer.truncate(len);
            if status == dougong_abi::STATUS_OK {
                return Ok(buffer);
            }
            return Err(String::from_utf8_lossy(&buffer).into_owned());
        }
    }

    /// Grants one provided service to a committed target activation.
    ///
    /// # Errors
    ///
    /// A non-OK host status (`grant_not_owned`, an uncommitted target, or a
    /// transport failure).
    pub fn grant(&self, target: &str, granted: &str) -> Result<(), String> {
        // SAFETY: the copied vtable is live until `teardown`; both names are
        // read-only for the call.
        let status = unsafe {
            (self.exports.grant)(
                self.exports.host_handle,
                target.as_ptr(),
                target.len(),
                granted.as_ptr(),
                granted.len(),
            )
        };
        if status == dougong_abi::STATUS_OK {
            Ok(())
        } else {
            Err(format!(
                "grant {granted} to {target} failed with host status {status}"
            ))
        }
    }
}

/// The wait slice (poll cadence while a waterfall is pending).
pub const WAIT_SLICE: Duration = Duration::from_millis(200);
/// The wait ceiling (a pending browser answer that never comes).
pub const MAX_WAIT: Duration = Duration::from_secs(600);

/// The approval `delegate` reply word (fail-closed: the ask continues down the
/// answerer chain).
pub const APPROVAL_DELEGATE: &str = "delegate";

/// The approval waterfall event name.
pub const EVENT_APPROVAL_REQUEST: &str = "approval/request";
/// The question waterfall event name.
pub const EVENT_USER_QUESTIONS_REQUEST: &str = "user-questions/request";

/// The mutable wait ceiling behind one mutex.
///
/// The production ceiling is [`MAX_WAIT`]; a test injects a millisecond-scale
/// value to exercise the budget exit (the poison recovery writes through so a
/// shorter injected ceiling is never silently lost).
#[derive(Debug)]
pub struct WaitBudget(Mutex<Duration>);

impl Default for WaitBudget {
    fn default() -> Self {
        Self(Mutex::new(MAX_WAIT))
    }
}

impl WaitBudget {
    /// The current ceiling.
    #[must_use]
    pub fn get(&self) -> Duration {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Overrides the ceiling (tests inject a millisecond-scale budget).
    pub fn set(&self, budget: Duration) {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = budget;
    }
}

/// The provisioning exits for one answerer wait (a stderr-documented reason).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitExit {
    /// The browser answered (a settlement was drained).
    Answered,
    /// The stop latch was set (teardown / shutdown).
    Stopped,
    /// The wait budget expired.
    Budget,
    /// No gateway is reachable (the settlement was never drained).
    Disconnected,
}

/// Starts one waterfall and polls `take-settled` until it settles.
///
/// Returns the settled outcome (`{kind,value?,error?}`) plus the exit reason.
/// A non-`Answered` exit maps the caller to a fail-closed delegate. Every
/// non-answered exit drains the settled queue once more first: a browser
/// answer that landed in the window must never vanish without a stderr note
/// naming its event id (PRD 19.2 clause 58 point 5).
///
/// # Errors
///
/// A `start-waterfall` transport failure (no gateway) is `Disconnected`.
pub fn start_and_wait(
    link: &WireLink,
    stop: &std::sync::atomic::AtomicBool,
    budget: &WaitBudget,
    event: &str,
    agent_id: &str,
    request: &Value,
) -> Result<(Option<Value>, WaitExit), WaitExit> {
    let Ok(event_id) = start_waterfall(link, event, agent_id, request) else {
        return Err(WaitExit::Disconnected);
    };
    let deadline = Instant::now() + budget.get();
    loop {
        if stop.load(Ordering::SeqCst) {
            note_late_reply(link, &event_id);
            return Ok((None, WaitExit::Stopped));
        }
        let Some(rows) = drain_settled(link) else {
            note_late_reply(link, &event_id);
            return Err(WaitExit::Disconnected);
        };
        let outcome = rows.into_iter().find_map(|row| {
            let matches = row.get("eventId").and_then(Value::as_str) == Some(event_id.as_str());
            matches.then(|| row.get("outcome").cloned())
        });
        if let Some(outcome) = outcome {
            return Ok((outcome, WaitExit::Answered));
        }
        if Instant::now() >= deadline {
            note_late_reply(link, &event_id);
            return Ok((None, WaitExit::Budget));
        }
        let _outcome = fr_timeout::WaitToken::new().wait_for(WAIT_SLICE);
    }
}

/// On a non-answered exit, checks whether the settlement nevertheless arrived
/// just now and writes a stderr diagnostic for the discarded reply (a late
/// browser answer must never vanish silently; PRD 19.2 clause 58 point 5).
fn note_late_reply(link: &WireLink, event_id: &str) {
    let Some(rows) = drain_settled(link) else {
        return;
    };
    if rows
        .iter()
        .any(|row| row.get("eventId").and_then(Value::as_str) == Some(event_id))
    {
        let _ = writeln!(
            std::io::stderr(),
            "{}: a late $events/result for {event_id} arrived after the waiter left; dropping it",
            crate::plugin_shell::PLUGIN_NAME
        );
    }
}

/// Starts one waterfall, returning its correlation id.
///
/// # Errors
///
/// A transport failure or a reply without an `eventId`.
pub fn start_waterfall(
    link: &WireLink,
    event: &str,
    agent_id: &str,
    request: &Value,
) -> Result<String, String> {
    let payload = json!({ "event": event, "agentId": agent_id, "request": request });
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    let reply = link.require(
        typert_gateway::SERVICE_NAME,
        typert_gateway::METHOD_START_WATERFALL,
        &bytes,
    )?;
    let document: Value = serde_json::from_slice(&reply).map_err(|error| error.to_string())?;
    document
        .get("eventId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "start-waterfall reply carries no eventId".to_owned())
}

/// Drains the gateway's settled queue (`None` on a transport failure).
fn drain_settled(link: &WireLink) -> Option<Vec<Value>> {
    let reply = link
        .require(
            typert_gateway::SERVICE_NAME,
            typert_gateway::METHOD_TAKE_SETTLED,
            b"{}",
        )
        .ok()?;
    let document: Value = serde_json::from_slice(&reply).ok()?;
    document.get("settled").and_then(Value::as_array).cloned()
}

/// Maps one settled outcome to the approval answerer reply (`{answer: word}`).
#[must_use]
pub fn approval_reply(outcome: Option<&Value>) -> Value {
    let word = outcome
        .and_then(|outcome| outcome.get("value"))
        .and_then(|value| value.get("answer"))
        .and_then(Value::as_str)
        .filter(|word| !word.is_empty())
        .unwrap_or(APPROVAL_DELEGATE);
    json!({ "answer": word })
}

/// Maps one settled outcome to the question answerer reply (`{answers:[...]}`).
///
/// A `result` carrying an `answers` array claims; anything else (a `next`, a
/// rejection, a cancellation, an absent outcome) delegates.
#[must_use]
pub fn question_reply(outcome: Option<&Value>) -> Value {
    if let Some(answers) = outcome
        .and_then(|outcome| outcome.get("value"))
        .and_then(|value| value.get("answers"))
        .and_then(Value::as_array)
    {
        return json!({ "answers": answers });
    }
    json!({ "delegate": true })
}

/// Writes one stderr diagnostic for a non-answered wait exit (the operator must
/// be able to tell a legitimate delegate from a stuck bridge).
pub fn report_wait_exit(what: &str, exit: WaitExit) {
    let reason = match exit {
        WaitExit::Answered => return,
        WaitExit::Stopped => "stop",
        WaitExit::Budget => "budget",
        WaitExit::Disconnected => "disconnect",
    };
    let _ = writeln!(
        std::io::stderr(),
        "{}: the {what} answerer left the wait without a reply ({reason}); delegating",
        crate::plugin_shell::PLUGIN_NAME
    );
}

#[cfg(test)]
mod tests {
    use super::{WaitExit, approval_reply, question_reply};
    use serde_json::json;

    #[test]
    fn approval_reply_reads_the_answer_word_or_delegates() {
        assert_eq!(
            approval_reply(Some(
                &json!({ "kind": "result", "value": { "answer": "allowed-once" } })
            )),
            json!({ "answer": "allowed-once" })
        );
        // A `next`, a null outcome, or an answer-less result delegates.
        assert_eq!(
            approval_reply(Some(&json!({ "kind": "next" }))),
            json!({ "answer": "delegate" })
        );
        assert_eq!(approval_reply(None), json!({ "answer": "delegate" }));
    }

    #[test]
    fn question_reply_claims_answers_or_delegates() {
        assert_eq!(
            question_reply(Some(
                &json!({ "kind": "result", "value": { "answers": [{"q": 0}] } })
            )),
            json!({ "answers": [{"q": 0}] })
        );
        assert_eq!(
            question_reply(Some(&json!({ "kind": "next" }))),
            json!({ "delegate": true })
        );
        assert_eq!(question_reply(None), json!({ "delegate": true }));
    }

    #[test]
    fn wait_exit_answered_is_not_reported() {
        // The reporting helper is silent on the answered exit (a smoke test of
        // the match arms; the stderr text itself is not asserted).
        super::report_wait_exit("approval", WaitExit::Answered);
    }
}
