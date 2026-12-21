use super::{
    HostLink, ShellState, SpillEnterFacts, SpillEnterMirror, SpillExitMirror, SpillLogEnterMirror,
    SpillLogExitMirror, route_of,
};
use crate::spill::SaveTextSpill;
use crate::spill_local::LocalSpillStore;
use crate::spill_policy::ImagePrice;
use crate::spill_policy::SpillSeams;
use crate::spill_policy::bound as spill_bound;
use crate::spill_policy::is_image;
use serde_json::Value;

/// The spill endpoint arm a frame belongs to (the Q101′A segment).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum SpillArm {
    /// The `tools/post-execute` callback.
    PostExecute,
    /// The `tools/ptc-dispatch-log` callback.
    DispatchLog,
}

/// Serves one spill two-leg frame (the dsh listener bodies): the enter
/// leg always defers (the dsh listener calls `next()` first); the exit
/// leg composes the listener's answer over the downstream decision.
///
/// # Errors
///
/// The malformed-frame refusal (the caller's wire shape, so a decode
/// failure is a tools-shell bug, not listener work).
pub(super) fn serve_spill_endpoint(
    state: &ShellState,
    payload: &[u8],
    arm: SpillArm,
) -> Result<Vec<u8>, String> {
    let frame: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("spill frame is invalid: {error}"))?;
    match frame.get("leg").and_then(Value::as_str) {
        Some("enter") => {
            let (token, facts) = match arm {
                SpillArm::PostExecute => {
                    let enter: SpillEnterMirror = serde_json::from_value(frame)
                        .map_err(|error| format!("spill enter frame is invalid: {error}"))?;
                    let facts = SpillEnterFacts {
                        agent: enter.call.agent,
                        name: enter.call.name,
                        call_id: enter.call.call_id,
                        parent: enter.call.parent,
                        is_error: enter.result.is_error(),
                        content: enter.result.content(),
                    };
                    (enter.token, facts)
                }
                SpillArm::DispatchLog => {
                    let enter: SpillLogEnterMirror = serde_json::from_value(frame)
                        .map_err(|error| format!("spill enter frame is invalid: {error}"))?;
                    let facts = SpillEnterFacts {
                        agent: enter.dispatch.exec.agent,
                        name: enter.dispatch.name,
                        call_id: enter.dispatch.sub_call_id,
                        parent: enter.dispatch.exec.parent,
                        is_error: enter.dispatch.is_error,
                        content: enter.dispatch.content,
                    };
                    (enter.token, facts)
                }
            };
            state
                .pending_spill
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert((arm, token), facts);
            serde_json::to_vec(&serde_json::json!({ "kind": "delegate" }))
                .map_err(|error| format!("spill reply encode failed: {error}"))
        }
        Some("exit") => match arm {
            SpillArm::PostExecute => serve_spill_post_execute_exit(state, arm, &frame),
            SpillArm::DispatchLog => serve_spill_dispatch_log_exit(state, arm, &frame),
        },
        other => Err(format!("spill frame leg is invalid: {other:?}")),
    }
}

/// The `tools/post-execute` exit leg (the dsh post-execute listener
/// body): the gate skips non-accept decisions, value replacements, and
/// the read tool; the PTC-parent text-only arm rides the dispatch-log
/// path; everything else bounds and composes the replacement.
pub(super) fn serve_spill_post_execute_exit(
    state: &ShellState,
    arm: SpillArm,
    frame: &Value,
) -> Result<Vec<u8>, String> {
    let exit: SpillExitMirror = serde_json::from_value(frame.clone())
        .map_err(|error| format!("spill exit frame is invalid: {error}"))?;
    let facts = state
        .pending_spill
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&(arm, exit.token));
    let Some(facts) = facts else {
        return Err(format!(
            "spill conversation {} has no enter leg (state bug)",
            exit.token
        ));
    };
    let Some(decision) = exit.decision else {
        return Err("spill exit frame lacks decision".to_owned());
    };
    // The dsh gate: `decision.kind !== 'accept' || Object.hasOwn(decision,
    // 'value') || exec.name === 'read'` — the decision passes untouched.
    let untouched = |decision: &Value| -> Result<Vec<u8>, String> {
        serde_json::to_vec(&serde_json::json!({
            "kind": "final",
            "decision": decision,
        }))
        .map_err(|error| format!("spill reply encode failed: {error}"))
    };
    if decision.get("kind").and_then(Value::as_str) != Some("accept")
        || decision.get("value").is_some_and(|value| !value.is_null())
        || facts.name == "read"
    {
        return untouched(&decision);
    }
    let has_images = decision_content(&decision, &facts).iter().any(is_image);
    if facts.parent.is_some() && !has_images {
        // Text-only PTC bindings retain their asynchronous log-only
        // spill path.
        return untouched(&decision);
    }
    let content = decision_content(&decision, &facts);
    let retained = run_spill_bound(
        state,
        facts.agent.as_deref(),
        &content,
        &facts.name,
        &facts.call_id,
        if facts.parent.is_some() {
            "dispatch"
        } else {
            "result"
        },
    );
    let Some(retained) = retained else {
        return untouched(&decision);
    };
    // The PTC outer-result capture: an error-free image dispatch whose
    // replacement lost its images ferries the retained blocks as a
    // ptc-mode context message.
    let ptc_context =
        (facts.parent.is_some() && !facts.is_error && has_images && !retained.iter().any(is_image))
            .then(|| ptc_mode_message(&retained));
    let decision = compose_accept(&decision, &retained, ptc_context);
    serde_json::to_vec(&serde_json::json!({
        "kind": "final",
        "decision": decision,
    }))
    .map_err(|error| format!("spill reply encode failed: {error}"))
}

/// The `tools/ptc-dispatch-log` exit leg (the dsh dispatch-log listener
/// body): the bounded log copy replaces the settled content when the
/// bound reshapes it.
pub(super) fn serve_spill_dispatch_log_exit(
    state: &ShellState,
    arm: SpillArm,
    frame: &Value,
) -> Result<Vec<u8>, String> {
    let exit: SpillLogExitMirror = serde_json::from_value(frame.clone())
        .map_err(|error| format!("spill exit frame is invalid: {error}"))?;
    let facts = state
        .pending_spill
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&(arm, exit.token));
    let Some(facts) = facts else {
        return Err(format!(
            "spill conversation {} has no enter leg (state bug)",
            exit.token
        ));
    };
    let retained = run_spill_bound(
        state,
        facts.agent.as_deref(),
        &exit.content,
        &facts.name,
        &facts.call_id,
        "dispatch",
    );
    let content = retained.unwrap_or(exit.content);
    serde_json::to_vec(&serde_json::json!({
        "kind": "final",
        "content": content,
    }))
    .map_err(|error| format!("spill reply encode failed: {error}"))
}

/// Runs the bound over the shell's seams, rendering the dsh catch-all
/// as the warn-plus-keep-inline outcome.
pub(super) fn run_spill_bound(
    state: &ShellState,
    session_id: Option<&str>,
    content: &[fr_wire::ContentBlock],
    tool_name: &str,
    call_id: &str,
    label: &str,
) -> Option<Vec<fr_wire::ContentBlock>> {
    let max_tokens = state.config.spill_max_inline_tokens?;
    let (remote_world, backend_error) =
        fr_llm::world_path::fetch_remote_world_fail_closed(|service, method, payload| {
            state.link.require(service, method, payload)
        });
    if let Some(error) = backend_error {
        spill_warn(&format!(
            "fr-compaction: {error}; treating the execution world as remote (no-path)"
        ));
    }
    let seams = WireSpillSeams {
        link: &state.link,
        store: &state.spill,
        remote_world,
    };
    match spill_bound(
        &seams, max_tokens, session_id, content, tool_name, call_id, label,
    ) {
        Ok(retained) => retained,
        Err(reason) => {
            spill_warn(&spill_failure_notice(&reason));
            None
        }
    }
}

/// The spill catch-all's warning skeleton (the dsh
/// `ctx.logger.warn(`spill-policy: ${reason}; keeping the inline
/// content`)` face): one composable so the 1:1 wording stays pinned.
pub(super) fn spill_failure_notice(reason: &str) -> String {
    format!("spill-policy: {reason}; keeping the inline content")
}

/// The decision's content: a content replacement wins over the enter
/// leg's dispatch-stage content (the dsh
/// `decision.content ?? result.content`).
pub(super) fn decision_content(
    decision: &Value,
    facts: &SpillEnterFacts,
) -> Vec<fr_wire::ContentBlock> {
    let replaced = decision
        .get("content")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .cloned()
                .map(|block| {
                    serde_json::from_value::<fr_wire::ContentBlock>(block)
                        .unwrap_or_else(|_| crate::spill_policy::text_block(""))
                })
                .collect::<Vec<_>>()
        });
    let Some(replaced) = replaced else {
        return facts.content.clone();
    };
    replaced
}

/// Composes the accept decision over the replacement (the dsh
/// `{kind:'accept', content: retained, ...additionalContexts}` spread).
pub(super) fn compose_accept(
    decision: &Value,
    retained: &[fr_wire::ContentBlock],
    ptc_context: Option<Value>,
) -> Value {
    let mut composed = serde_json::json!({
        "kind": "accept",
        "content": retained,
    });
    let mut contexts = decision
        .get("additionalContexts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if let Some(context) = ptc_context {
        contexts.push(context);
    }
    if !contexts.is_empty() {
        composed["additionalContexts"] = Value::Array(contexts);
    }
    composed
}

/// Builds the ptc-mode context message (the dsh
/// `createUserMessage({content, source: {kind: 'ptc-mode'}})`; the
/// message id mints a fresh uuid v4 like every producer-side id).
pub(super) fn ptc_mode_message(content: &[fr_wire::ContentBlock]) -> Value {
    serde_json::json!({
        "role": "user",
        "id": uuid::Uuid::new_v4().to_string(),
        "content": content,
        "source": { "kind": "ptc-mode" },
    })
}

/// The spill warning sink (the dsh `ctx.logger.warn` in the spill
/// catch-all template).
pub(super) fn spill_warn(message: &str) {
    eprintln!("{message}");
}

/// The spill-policy wire seams: the require clients the endpoints read
/// (the dsh `ctx` faces; the attachments read stays soft — an undeclared
/// or uncommitted provider is the absent arm). The local backend and the
/// advertised remote-world bit ride the struct (the pure path mapping no
/// longer requires the fr-tools-builtin fs lock).
pub(super) struct WireSpillSeams<'a> {
    pub(super) link: &'a HostLink,
    pub(super) store: &'a LocalSpillStore,
    pub(super) remote_world: bool,
}

impl SpillSeams for WireSpillSeams<'_> {
    fn estimate(&self, blocks: &[fr_wire::ContentBlock]) -> Result<u64, String> {
        let payload = serde_json::json!({ "blocks": blocks });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("estimate encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::token_meter::SERVICE_NAME,
            fr_wire::services::token_meter::METHOD_ESTIMATE_CONTENT,
            &bytes,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("estimate decode failed: {error}"))?;
        parsed
            .get("tokens")
            .and_then(Value::as_u64)
            .ok_or_else(|| "estimate reply lacks tokens".to_owned())
    }

    fn price_images(
        &self,
        provider: &str,
        model: &str,
        images: &[fr_wire::ContentBlock],
    ) -> Result<Vec<ImagePrice>, String> {
        let payload = serde_json::json!({ "provider": provider, "model": model, "images": images });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("pricing encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::llm::SERVICE_NAME,
            fr_wire::services::llm::METHOD_IMAGE_REQUEST_PRICING,
            &bytes,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("pricing decode failed: {error}"))?;
        let prices = parsed
            .get("prices")
            .ok_or_else(|| "pricing reply lacks prices".to_owned())?;
        if prices.is_null() {
            // A route without declared pricing keeps the estimator (the
            // dsh soft-get `undefined` folds into the same refusal as a
            // missing route).
            return Err(crate::spill_policy::no_image_calculator());
        }
        let prices = prices
            .as_array()
            .ok_or_else(|| "pricing reply is not a list".to_owned())?;
        prices
            .iter()
            .map(|price| {
                Ok(ImagePrice {
                    visual_tokens: price
                        .get("visualTokens")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| "price lacks visualTokens".to_owned())?,
                    text: price
                        .get("text")
                        .and_then(Value::as_str)
                        .ok_or_else(|| "price lacks text".to_owned())?
                        .to_owned(),
                })
            })
            .collect()
    }

    fn image_access(&self, reference: &fr_wire::ImageAttachmentRef) -> Option<String> {
        if self.remote_world {
            return None;
        }
        let payload = serde_json::json!({ "ref": reference });
        let bytes = serde_json::to_vec(&payload).ok()?;
        // The attachments read stays soft: a refused require is the
        // absent provider (the dsh `ctx.get` undefined arm).
        // plugin-wiring-waiver: soft-optional - image host path falls back
        // to None when the optional attachments provider is absent.
        let reply = self
            .link
            .require(
                fr_wire::services::attachments::SERVICE_NAME,
                fr_wire::services::attachments::METHOD_IMAGE_HOST_PATH,
                &bytes,
            )
            .ok()?;
        let parsed: Value = serde_json::from_slice(&reply).ok()?;
        let host_path = parsed.get("path")?.as_str()?;
        fr_llm::world_path::process_path_from_host_path(self.remote_world, host_path)
    }

    fn request_header_route(&self, session_id: &str) -> Result<Option<(String, String)>, String> {
        let payload = serde_json::json!({ "id": session_id });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("request-header encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_REQUEST_HEADER,
            &bytes,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("request-header decode failed: {error}"))?;
        // The `{header: {config}, reason}` envelope (the session-view
        // precedent); the config carries the routed provider/model.
        let config = parsed.get("header").and_then(|header| header.get("config"));
        Ok(route_of(config))
    }

    fn agent_route(&self, session_id: &str) -> Result<Option<(String, String)>, String> {
        let payload = serde_json::json!({ "sessionId": session_id });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("agent status encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_STATUS,
            &bytes,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("agent status decode failed: {error}"))?;
        Ok(route_of(Some(&parsed)))
    }

    fn save_text(&self, save: &SaveTextSpill) -> Result<crate::spill::SpillRef, String> {
        // The one-crate fold: the spill endpoints read the local backend
        // in-process (a self-instance require is the deterministic
        // reentrancy refusal).
        crate::spill::SpillStore::save_text(self.store, save)
    }
}
