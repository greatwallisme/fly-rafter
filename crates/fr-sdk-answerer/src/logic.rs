//! The answerer endpoint chain adapter: registration with the two
//! providers and the non-blocking begin/poll/cancel wait loop.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use fr_wire::sdk;
use fr_wire::services::{approval, tools, user_questions};

use crate::seam::Seam;

/// How long the poll loop sleeps between handshake observations.
const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// The bounded linger after an activation-dead cancel before the endpoint
/// answers with its fail-closed fallback.
const DEAD_CANCEL_BUDGET: Duration = Duration::from_secs(1);

/// The registration tokens returned by the two providers.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Registrations {
    /// The approval answerer token.
    pub approval: Option<u64>,
    /// The user-questions answerer token.
    pub questions: Option<u64>,
}

impl Registrations {
    /// Whether any endpoint is registered.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.approval.is_none() && self.questions.is_none()
    }
}

/// Writes one diagnostic to stderr without the print-macro lint family.
fn warn(message: &str) {
    eprintln!("fr: {PLUGIN}: {message}");
}

const PLUGIN: &str = crate::wire::PLUGIN_NAME;

/// Grants both providers access to `sdk-answerer` and registers the two
/// endpoint methods (the old fr-sdk setup registration, now owned by
/// this activation).
///
/// A failed registration rolls back the half-registered pair and logs;
/// setup still succeeds so the SDK protocol remains usable with the
/// provider chain's fallback answerers.
#[must_use]
pub fn register(seam: &dyn Seam) -> Registrations {
    for target in [approval::SERVICE_NAME, user_questions::SERVICE_NAME] {
        if let Err(error) = seam.grant(target, sdk::ANSWERER_SERVICE) {
            warn(&format!(
                "answerer grant to {target} failed; endpoint bridging is unavailable: {error}"
            ));
            return Registrations::default();
        }
    }
    let approval_token = match register_one(
        seam,
        approval::SERVICE_NAME,
        approval::METHOD_REGISTER_ANSWERER,
        sdk::ANSWERER_METHOD_APPROVAL,
    ) {
        Ok(token) => token,
        Err(error) => {
            warn(&format!(
                "approval answerer endpoint registration failed; endpoint bridging is unavailable: {error}"
            ));
            return Registrations::default();
        }
    };
    match register_one(
        seam,
        user_questions::SERVICE_NAME,
        user_questions::METHOD_REGISTER_ANSWERER,
        sdk::ANSWERER_METHOD_QUESTION,
    ) {
        Ok(questions_token) => Registrations {
            approval: Some(approval_token),
            questions: Some(questions_token),
        },
        Err(error) => {
            if let Err(rollback) = seam.require(
                approval::SERVICE_NAME,
                approval::METHOD_UNREGISTER_ANSWERER,
                &json!({ "token": approval_token }),
            ) {
                warn(&format!(
                    "approval answerer rollback failed after question registration error: {rollback}"
                ));
            }
            warn(&format!(
                "question answerer endpoint registration failed; endpoint bridging is unavailable: {error}"
            ));
            Registrations::default()
        }
    }
}

/// Registers one answerer endpoint and reads back its token.
fn register_one(
    seam: &dyn Seam,
    service: &str,
    method: u32,
    answerer_method: u32,
) -> Result<u64, String> {
    let reply = seam.require(
        service,
        method,
        &json!({
            "endpoint": {
                "service": sdk::ANSWERER_SERVICE,
                "method": answerer_method,
            }
        }),
    )?;
    reply
        .get("token")
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("{service} register-answerer reply carries no token"))
}

/// Unregisters the endpoint tokens (shutdown cleanup; failures logged).
pub fn unregister(seam: &dyn Seam, registrations: &Registrations) {
    if let Some(token) = registrations.approval
        && let Err(error) = seam.require(
            approval::SERVICE_NAME,
            approval::METHOD_UNREGISTER_ANSWERER,
            &json!({ "token": token }),
        )
    {
        warn(&format!("approval answerer unregister failed: {error}"));
    }
    if let Some(token) = registrations.questions
        && let Err(error) = seam.require(
            user_questions::SERVICE_NAME,
            user_questions::METHOD_UNREGISTER_ANSWERER,
            &json!({ "token": token }),
        )
    {
        warn(&format!("question answerer unregister failed: {error}"));
    }
}

/// Serves one `sdk-answerer` approval or question endpoint call.
///
/// # Errors
///
/// Returns the begin handshake refusal or reply decode text; a settled
/// provider-side refusal is returned as the endpoint's answer document.
pub fn answer(seam: &dyn Seam, kind: &str, payload: &Value) -> Result<Value, String> {
    let started = seam.require(
        sdk::STARTUP_SERVICE,
        sdk::STARTUP_METHOD_ANSWER_BEGIN,
        &json!({ "kind": kind, "payload": payload }),
    )?;
    if let Some(reply) = started.get("reply") {
        return Ok(reply.clone());
    }
    let request_id = started
        .get("pending")
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("{kind} answer-begin reply carries no pending id"))?;
    let token = started.get("token").and_then(Value::as_u64);
    let mut cancel_cause: Option<&'static str> = None;
    let mut dead = false;
    let mut dead_at: Option<Instant> = None;
    loop {
        if !dead && !seam.activation_alive() {
            dead = true;
            dead_at = Some(Instant::now());
            if cancel_cause.is_none() {
                let cancelled = seam.require(
                    sdk::STARTUP_SERVICE,
                    sdk::STARTUP_METHOD_ANSWER_CANCEL,
                    &json!({ "requestId": request_id, "cause": sdk::CANCEL_CAUSE_SHUTDOWN }),
                );
                match cancelled {
                    Ok(_) => cancel_cause = Some(sdk::CANCEL_CAUSE_SHUTDOWN),
                    Err(error) => {
                        warn(&format!(
                            "shutdown answer-cancel failed for request {request_id}: {error}"
                        ));
                        return Ok(fallback_reply(kind, None, true));
                    }
                }
            }
        }
        if cancel_cause.is_none()
            && let Some(token) = token
            && let Ok(aborted) = seam.require(
                tools::SERVICE_NAME,
                tools::METHOD_ABORT_STATE,
                &json!({ "token": token }),
            )
            && aborted.get("aborted").and_then(Value::as_bool) == Some(true)
        {
            let cancelled = seam.require(
                sdk::STARTUP_SERVICE,
                sdk::STARTUP_METHOD_ANSWER_CANCEL,
                &json!({ "requestId": request_id, "cause": sdk::CANCEL_CAUSE_TOOL }),
            );
            match cancelled {
                Ok(_) => cancel_cause = Some(sdk::CANCEL_CAUSE_TOOL),
                Err(error) => {
                    warn(&format!(
                        "tool answer-cancel failed for request {request_id}: {error}"
                    ));
                    return Ok(fallback_reply(kind, Some(sdk::CANCEL_CAUSE_TOOL), dead));
                }
            }
        }
        match seam.require(
            sdk::STARTUP_SERVICE,
            sdk::STARTUP_METHOD_ANSWER_POLL,
            &json!({ "requestId": request_id }),
        ) {
            Ok(polled) => {
                if let Some(reply) = polled.get("reply") {
                    return Ok(reply.clone());
                }
            }
            Err(error) => {
                warn(&format!(
                    "answer-poll failed for request {request_id} (kind {kind}): {error}"
                ));
                return Ok(fallback_reply(kind, cancel_cause, dead));
            }
        }
        if let Some(started_at) = dead_at
            && started_at.elapsed() >= DEAD_CANCEL_BUDGET
        {
            return Ok(fallback_reply(kind, cancel_cause, true));
        }
        let _outcome = fr_timeout::WaitToken::new().wait_for(POLL_INTERVAL);
    }
}

/// The fail-closed reply when the server handshake stops answering.
fn fallback_reply(kind: &str, cause: Option<&str>, dead: bool) -> Value {
    match kind {
        sdk::ANSWER_KIND_APPROVAL => {
            let answer = if cause == Some(sdk::CANCEL_CAUSE_TOOL) {
                "cancelled"
            } else {
                "unavailable"
            };
            json!({ "answer": answer })
        }
        sdk::ANSWER_KIND_QUESTION => {
            let cancelled = dead || cause.is_some();
            let (code, message) = if cancelled {
                ("ASK_ABORTED", sdk::QUESTION_CANCELLED_MESSAGE)
            } else {
                ("PROVIDER_ERROR", sdk::QUESTION_PROVIDER_ERROR_MESSAGE)
            };
            json!({
                "error": {
                    "code": code,
                    "message": message,
                    "name": "UserQuestionError",
                }
            })
        }
        _ => json!({ "delegate": true }),
    }
}
