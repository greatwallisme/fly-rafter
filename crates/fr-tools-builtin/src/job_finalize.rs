// Rust guideline compliant 2026-12-29
//! The job tools' `finalizeContent` listeners (dsh `tool-jobs`'s
//! `finalizeJobContent`): the producer's output cap bounds the rendered
//! `job_output`/`job_kill` content after the tool pipeline settles.
//!
//! The enter leg parks the call and result under the listener token; the
//! exit leg takes the downstream decision and, when the fitting applies,
//! replaces the content with the byte-capped render.

use serde_json::{Value, json};

use crate::service::BuiltinTools;

/// Serves one job finalize listener call (the post-execute CPS face).
///
/// # Errors
///
/// The missing-token refusal, the missing-enter-park refusal, or the
/// reply encode failure.
pub fn serve_job_finalize(
    tools: &BuiltinTools,
    method: u32,
    request: &Value,
) -> Result<Vec<u8>, String> {
    let finalizes = tools.notices().finalizes();
    let token = request.get("token").and_then(Value::as_u64);
    let Some(token) = token else {
        return Err("finalize listener frame requires token".to_owned());
    };
    if request.get("leg").and_then(Value::as_str) == Some("enter") {
        let call = request.get("call").cloned().unwrap_or(Value::Null);
        let result = request.get("result").cloned().unwrap_or(Value::Null);
        finalizes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert((method, token), (call, result));
        return serde_json::to_vec(&json!({ "kind": "delegate" }))
            .map_err(|error| format!("finalize reply encode failed: {error}"));
    }
    let Some((call, result)) = finalizes
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&(method, token))
    else {
        return Err(format!(
            "finalize exit leg has no parked enter for token {token}"
        ));
    };
    let decision = request.get("decision").cloned().unwrap_or(Value::Null);
    if decision.get("kind").and_then(Value::as_str) != Some("accept") {
        // A downstream replacement or block rides through verbatim: the
        // dsh finalizer only adjusts the default rendering.
        return serde_json::to_vec(&json!({ "kind": "final", "decision": decision }))
            .map_err(|error| format!("finalize reply encode failed: {error}"));
    }
    let Some(content) = finalize_job_content(tools, &call, &result) else {
        return serde_json::to_vec(&json!({ "kind": "final", "decision": decision }))
            .map_err(|error| format!("finalize reply encode failed: {error}"));
    };
    let contexts = decision
        .get("additionalContexts")
        .cloned()
        .unwrap_or_else(|| json!([]));
    serde_json::to_vec(&json!({
        "kind": "final",
        "decision": {
            "kind": "accept",
            "content": content,
            "additionalContexts": contexts,
        },
    }))
    .map_err(|error| format!("finalize reply encode failed: {error}"))
}

/// The dsh `finalizeJobContent`: the producer's cap for the named job
/// bounds the rendered content — the default rendering keeps its
/// output/status split only while intact; anything else gets the
/// single-text tail fit; a multi-block or non-text content passes
/// through.
fn finalize_job_content(tools: &BuiltinTools, call: &Value, result: &Value) -> Option<Vec<Value>> {
    let max_bytes = visible_output_limit(tools.seams(), call)?;
    let is_error = result.get("kind").and_then(Value::as_str) == Some("failure");
    let content_blocks = result.get("content").and_then(Value::as_array)?.clone();
    if call.get("name").and_then(Value::as_str) == Some("job_output") && !is_error {
        let value = result.get("value").cloned().unwrap_or(Value::Null);
        let text = value.get("text").and_then(Value::as_str).unwrap_or("");
        let body = if text.is_empty() {
            "(no new output)".to_owned()
        } else {
            text.to_owned()
        };
        let content = body.strip_suffix('\n').unwrap_or(&body).to_owned();
        let suffix = format!(
            "\n{}",
            crate::job_tools::status_line(&value.get("job").cloned().unwrap_or(Value::Null))
        );
        if raw_single_text(&content_blocks) == Some(format!("{content}{suffix}")) {
            return Some(vec![json!({
                "type": "text",
                "text": crate::job_tools::fit_with_suffix(
                    &content,
                    &suffix,
                    Some(max_bytes),
                    "\n[output truncated]",
                ),
            })]);
        }
    }
    bound_single_text(&content_blocks, max_bytes)
}

/// The producer's cap for the job a `job_output` or `job_kill` call
/// names, when it is visible to the caller (dsh `visibleOutputLimit`).
fn visible_output_limit(seams: &dyn crate::tools::Seams, call: &Value) -> Option<f64> {
    let name = call.get("name").and_then(Value::as_str)?;
    if name != "job_output" && name != "job_kill" {
        return None;
    }
    let job_id = call
        .get("arguments")
        .and_then(|arguments| arguments.get("job_id"))
        .and_then(Value::as_str)?;
    if job_id.is_empty() {
        return None;
    }
    let jobs = seams
        .jobs_list(call.get("agent").and_then(Value::as_str))
        .ok()?;
    jobs.as_array()?.iter().find_map(|job| {
        let matches = job.get("id").and_then(Value::as_str) == Some(job_id);
        matches.then(|| job.get("output_limit_bytes").and_then(Value::as_f64))?
    })
}

/// The exactly-one-text-block shape test (dsh `rawSingleText`).
fn raw_single_text(content: &[Value]) -> Option<String> {
    if content.len() != 1 {
        return None;
    }
    let block = &content[0];
    if block.get("type").and_then(Value::as_str) != Some("text") {
        return None;
    }
    block.get("text").and_then(Value::as_str).map(str::to_owned)
}

/// The single-text tail fit (dsh `boundSingleText`): one text block
/// bounds; anything else passes through untouched.
fn bound_single_text(content: &[Value], max_bytes: f64) -> Option<Vec<Value>> {
    if content.len() != 1 {
        return None;
    }
    let block = &content[0];
    if block.get("type").and_then(Value::as_str) != Some("text") {
        return None;
    }
    let text = block.get("text").and_then(Value::as_str)?;
    Some(vec![json!({
        "type": "text",
        "text": crate::job_tools::fit_with_suffix(text, "", Some(max_bytes), "\n[result truncated]"),
    })])
}
