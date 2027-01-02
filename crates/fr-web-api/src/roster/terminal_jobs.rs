// Rust guideline compliant 2026-11-26
//! The W4-c roster adapters (appendix v3 §8.5 rows 3-4/§11.3 rows
//! 445-455).
//!
//! The `terminal` unary set (six W4-c methods plus the 0.4 `handBack`)
//! rides the fr-shell browser band and
//! the `job` three-method set the fr-shell jobs observation band. The
//! dsh controllers answer value-shaped `RemoteError`s and stream
//! frames; this adapter forwards the same payloads across the wire and
//! keeps the dsh refusal texts verbatim. The stream tails ride the
//! adapter-poll judgment: `terminal/retain` and `terminal/attach` open
//! through the domain's stream faces (`{streamId, open}`), and
//! `job.list`/`job.follow` open through the observation band, each
//! naming the adapter tail the gateway's 16 ms poll drains.

use serde_json::{Value, json};

use fr_wire::services::jobs as jobs_wire;
use fr_wire::services::terminals_browser as terminals_wire;
use fr_wire::web_rpc::{RpcError, RpcResult};

use crate::services::Services;

/// Calls the fr-shell browser band and projects the transport refusal
/// onto `gateway/internal` (the domain answers its business values —
/// including the `{error:{code,message,details}}` refusals — on the OK
/// channel, so this is a pure transport mapping).
#[expect(
    clippy::map_unwrap_or,
    reason = "the refusal probe borrows the reply while the OK arm moves it; the map/unwrap_or_else pair is the only borrow-safe shape (the option_if_let_else alternative cannot express it)"
)]
fn call_terminals(services: &dyn Services, wire_method: u32, payload: &Value) -> RpcResult {
    let projected = |error: &Value| {
        // The domain refusals are values (the dsh RemoteError face
        // projects onto the wire error).
        RpcResult::failure(RpcError::new(
            error
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or(fr_wire::web_rpc::CODE_INTERNAL),
            error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            error.get("details").cloned().unwrap_or_else(|| json!({})),
        ))
    };
    match services.call(terminals_wire::SERVICE_NAME, wire_method, payload) {
        Ok(reply) => reply
            .get("error")
            .map(projected)
            .unwrap_or_else(|| RpcResult::value(reply)),
        Err(error) => RpcResult::failure(RpcError::new(
            fr_wire::web_rpc::CODE_INTERNAL,
            error,
            json!({}),
        )),
    }
}

/// Calls the fr-shell jobs band with the same transport mapping.
fn call_jobs(services: &dyn Services, wire_method: u32, payload: &Value) -> RpcResult {
    match services.call(jobs_wire::SERVICE_NAME, wire_method, payload) {
        Ok(reply) => RpcResult::value(reply),
        Err(error) => RpcResult::failure(RpcError::new(
            fr_wire::web_rpc::CODE_INTERNAL,
            error,
            json!({}),
        )),
    }
}

/// Reads the working directory for one session (the dsh
/// `lookup:agent`-resolved `workingDirectory.get` twin; the working
/// directory face materializes any session id, so the read never
/// refuses on an unknown session).
#[must_use]
fn working_directory(services: &dyn Services, session_id: &str) -> String {
    services
        .call(
            fr_wire::services::working_directory::SERVICE_NAME,
            fr_wire::services::working_directory::METHOD_GET,
            &json!({ "agent": session_id }),
        )
        .ok()
        .and_then(|reply| reply.get("cwd").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_else(|| "/".to_owned())
}

/// Dispatches one `terminal/*` unary call, answering `Some` when this
/// namespace owns it and `None` otherwise.
#[must_use]
pub fn terminal_dispatch(services: &dyn Services, method: &str, args: &Value) -> Option<RpcResult> {
    let session = |args: &Value| {
        args.get("agentId")
            .or_else(|| args.get("sessionId"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    match method {
        "environment" => {
            let agent = session(args);
            let payload = json!({ "sessionId": agent, "cwd": working_directory(services, &agent) });
            Some(call_terminals(
                services,
                terminals_wire::METHOD_ENVIRONMENT,
                &payload,
            ))
        }
        "shells" => {
            let agent = session(args);
            Some(call_terminals(
                services,
                terminals_wire::METHOD_SHELLS,
                &json!({ "sessionId": agent }),
            ))
        }
        "list" => Some(call_terminals(
            services,
            terminals_wire::METHOD_LIST,
            &json!({ "sessionId": args.get("sessionId").cloned().unwrap_or(Value::Null) }),
        )),
        "create" => {
            let agent = session(args);
            let payload = json!({
                "sessionId": agent,
                "cwd": working_directory(services, &agent),
                "request": args.get("request").cloned().unwrap_or(Value::Null),
            });
            Some(call_terminals(
                services,
                terminals_wire::METHOD_CREATE,
                &payload,
            ))
        }
        "rename" => Some(call_terminals(
            services,
            terminals_wire::METHOD_RENAME,
            &json!({
                "sessionId": session(args),
                "id": args.get("id").cloned().unwrap_or(Value::Null),
                "title": args.get("title").cloned().unwrap_or(Value::Null),
            }),
        )),
        "handBack" => Some(call_terminals(
            services,
            terminals_wire::METHOD_HAND_BACK,
            &json!({
                "sessionId": session(args),
                "id": args.get("id").cloned().unwrap_or(Value::Null),
                "confirmed": args.get("confirmed").and_then(Value::as_bool).unwrap_or(false),
            }),
        )),
        "close" => Some(call_terminals(
            services,
            terminals_wire::METHOD_CLOSE,
            &json!({
                "sessionId": session(args),
                "id": args.get("id").cloned().unwrap_or(Value::Null),
            }),
        )),
        _ => None,
    }
}

/// Dispatches one `job/*` unary call (the human kill; the dsh one-story
/// not-found arm rides the domain's value channel).
#[must_use]
#[expect(
    clippy::map_unwrap_or,
    reason = "the refusal probe borrows the envelope while the OK arm moves it; the map/unwrap_or_else pair is the only borrow-safe shape (the option_if_let_else alternative cannot express it)"
)]
pub fn job_dispatch(services: &dyn Services, method: &str, args: &Value) -> Option<RpcResult> {
    match method {
        "kill" => {
            let reply = call_jobs(
                services,
                jobs_wire::METHOD_WEB_KILL,
                &json!({
                    "sessionId": args.get("sessionId").cloned().unwrap_or(Value::Null),
                    "jobId": args.get("jobId").cloned().unwrap_or(Value::Null),
                }),
            );
            // The not-found refusal is a value inside the OK envelope
            // (the dsh RemoteError face projects onto the wire error).
            let projected = |error: &Value| {
                RpcResult::failure(RpcError::new(
                    error
                        .get("code")
                        .and_then(Value::as_str)
                        .unwrap_or(fr_wire::web_rpc::CODE_INTERNAL),
                    error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    error.get("details").cloned().unwrap_or_else(|| json!({})),
                ))
            };
            Some(match reply {
                RpcResult::Ok(success) => success
                    .value
                    .as_ref()
                    .and_then(|value| value.get("error"))
                    .map(projected)
                    .unwrap_or_else(|| RpcResult::Ok(success)),
                failure @ RpcResult::Err(_) => failure,
            })
        }
        _ => None,
    }
}

/// One stream-open answer: the opening frames plus the adapter-poll
/// tail identity (the workspace follow open shape).
#[derive(Debug)]
pub struct TerminalStreamOpen {
    /// The opening frames the gateway queues before the poll tail runs.
    pub frames: Vec<Value>,
    /// The tail document (`{kind:'adapter', streamId, cursor}`).
    pub tail: Value,
}

/// The adapter tail for one minted domain stream (the domain's
/// `{streamId, open}` answer names the poll identity; the cursor opens
/// at 0 and the domain's poll face owns the advance).
fn stream_open(open: &Value) -> TerminalStreamOpen {
    let stream_id = open
        .get("streamId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    TerminalStreamOpen {
        frames: vec![open.get("open").cloned().unwrap_or_else(|| Value::Null)],
        tail: json!({
            "kind": "adapter",
            "streamId": stream_id,
            "cursor": 0,
        }),
    }
}

/// Opens one `terminal/retain` stream (the dsh hold face; the opening
/// `retained` frame answers at open, the generation drains through the
/// poll).
///
/// # Errors
///
/// The domain refusal (unavailable shapes ride the value channel, so
/// only a transport fault rejects here).
pub fn terminal_retain_open(
    services: &dyn Services,
    args: &Value,
) -> Result<TerminalStreamOpen, RpcError> {
    let reply = call_terminals(
        services,
        terminals_wire::METHOD_RETAIN_OPEN,
        &json!({
            "sessionId": args.get("sessionId").cloned().unwrap_or(Value::Null),
            "id": args.get("id").cloned().unwrap_or(Value::Null),
        }),
    );
    let document = match reply {
        RpcResult::Ok(success) => success.value.unwrap_or(Value::Null),
        RpcResult::Err(failure) => return Err(failure.error),
    };
    if let Some(error) = document.get("error") {
        return Err(RpcError::new(
            error
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or(fr_wire::web_rpc::CODE_INTERNAL),
            error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            error.get("details").cloned().unwrap_or_else(|| json!({})),
        ));
    }
    Ok(stream_open(document.get("stream").unwrap_or(&Value::Null)))
}

/// Opens one `terminal/watch` stream (the dsh whole-roster stream; the
/// opening `WebTerminalInfo[]` roster answers at open, then a fresh
/// whole roster whenever the retained set changes).
///
/// # Errors
///
/// The domain refusal (the same projection as retain).
pub fn terminal_watch_open(
    services: &dyn Services,
    args: &Value,
) -> Result<TerminalStreamOpen, RpcError> {
    let reply = call_terminals(
        services,
        terminals_wire::METHOD_WATCH_OPEN,
        &json!({ "sessionId": args.get("sessionId").cloned().unwrap_or(Value::Null) }),
    );
    let document = match reply {
        RpcResult::Ok(success) => success.value.unwrap_or(Value::Null),
        RpcResult::Err(failure) => return Err(failure.error),
    };
    if let Some(error) = document.get("error") {
        return Err(RpcError::new(
            error
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or(fr_wire::web_rpc::CODE_INTERNAL),
            error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            error.get("details").cloned().unwrap_or_else(|| json!({})),
        ));
    }
    Ok(stream_open(document.get("stream").unwrap_or(&Value::Null)))
}

/// Opens one `terminal/attach` stream (the dsh screen-recovery face;
/// the opening `snapshot` frame answers at open, uplink input rides the
/// gateway's `UPLINK` deposit, and the poll drains output/state/ack).
///
/// # Errors
///
/// The domain refusal (the same projection as retain).
pub fn terminal_attach_open(
    services: &dyn Services,
    args: &Value,
) -> Result<TerminalStreamOpen, RpcError> {
    let reply = call_terminals(
        services,
        terminals_wire::METHOD_ATTACH_OPEN,
        &json!({
            "sessionId": args
                .get("agentId")
                .or_else(|| args.get("sessionId"))
                .cloned()
                .unwrap_or(Value::Null),
            "id": args.get("id").cloned().unwrap_or(Value::Null),
            "projection": args.get("projection").cloned().unwrap_or(Value::Null),
        }),
    );
    let document = match reply {
        RpcResult::Ok(success) => success.value.unwrap_or(Value::Null),
        RpcResult::Err(failure) => return Err(failure.error),
    };
    if let Some(error) = document.get("error") {
        return Err(RpcError::new(
            error
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or(fr_wire::web_rpc::CODE_INTERNAL),
            error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            error.get("details").cloned().unwrap_or_else(|| json!({})),
        ));
    }
    Ok(stream_open(document.get("stream").unwrap_or(&Value::Null)))
}

/// Opens one `job/list` stream (the dsh roster face): the opening
/// `rows` frame answers at open (the whole visible set), and the poll
/// reads the rows feed at the minted token.
///
/// # Errors
///
/// A transport fault rejects; the domain's rows read never refuses a
/// valid session.
pub fn job_list_open(
    services: &dyn Services,
    args: &Value,
) -> Result<TerminalStreamOpen, RpcError> {
    let session = args.get("sessionId").cloned().unwrap_or(Value::Null);
    let reply = call_jobs(
        services,
        jobs_wire::METHOD_LIFECYCLE_SUBSCRIBE,
        &json!({ "sessionId": session }),
    );
    let token = match reply {
        RpcResult::Ok(opened) => opened
            .value
            .and_then(|value| value.get("token").and_then(Value::as_u64)),
        RpcResult::Err(failure) => return Err(failure.error),
    };
    let rows = call_jobs(
        services,
        jobs_wire::METHOD_ROWS,
        &json!({ "token": token.unwrap_or_default() }),
    );
    match rows {
        RpcResult::Ok(success) => {
            let rows = success
                .value
                .and_then(|value| value.get("rows").cloned())
                .unwrap_or_else(|| json!([]));
            Ok(TerminalStreamOpen {
                frames: vec![json!({
                    "type": "rows",
                    "jobs": rows,
                })],
                tail: json!({
                    "kind": "adapter",
                    "streamId": format!("job-list-{}", token.unwrap_or_default()),
                    "cursor": 0,
                }),
            })
        }
        RpcResult::Err(failure) => Err(failure.error),
    }
}

/// Opens one `job/follow` stream (the dsh observation face): the
/// opening `opened` anchor frame answers at open, the poll drains
/// coalesced output then the terminal status.
///
/// # Errors
///
/// The value-shaped `job/not-found` refusal (the domain's fenced read
/// arm) projects onto the stream's error frame.
pub fn job_follow_open(
    services: &dyn Services,
    args: &Value,
) -> Result<TerminalStreamOpen, RpcError> {
    let payload = json!({
        "sessionId": args.get("sessionId").cloned().unwrap_or(Value::Null),
        "jobId": args.get("jobId").cloned().unwrap_or(Value::Null),
        "from": args.get("from").cloned().unwrap_or(Value::Null),
    });
    let reply = call_jobs(services, jobs_wire::METHOD_FOLLOW_OPEN, &payload);
    let document = match reply {
        RpcResult::Ok(success) => success.value.unwrap_or(Value::Null),
        RpcResult::Err(failure) => return Err(failure.error),
    };
    if let Some(error) = document.get("error") {
        return Err(RpcError::new(
            error
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or(fr_wire::web_rpc::CODE_INTERNAL),
            error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            error.get("details").cloned().unwrap_or_else(|| json!({})),
        ));
    }
    let token = document
        .get("token")
        .and_then(Value::as_u64)
        .unwrap_or_default();
    Ok(TerminalStreamOpen {
        frames: vec![json!({
            "type": "opened",
            "job": document.get("opened").cloned().unwrap_or(Value::Null),
            "from": document.get("cursor").cloned().unwrap_or(Value::Null),
        })],
        tail: json!({
            "kind": "adapter",
            "streamId": format!("job-follow-{token}"),
            "cursor": 0,
        }),
    })
}

/// The W4-c stream endpoints this adapter owns (the
/// `workspace_stream_dispatch` shape; `None` leaves the endpoint to the
/// session adapter).
#[must_use]
pub fn terminal_job_stream_dispatch(
    services: &dyn Services,
    endpoint: &str,
    args: &Value,
) -> Option<Result<TerminalStreamOpen, RpcError>> {
    match endpoint {
        "terminal/retain" => Some(terminal_retain_open(services, args)),
        "terminal/attach" => Some(terminal_attach_open(services, args)),
        "terminal/watch" => Some(terminal_watch_open(services, args)),
        "job/list" => Some(job_list_open(services, args)),
        "job/follow" => Some(job_follow_open(services, args)),
        _ => None,
    }
}

/// Deposits one uplink item onto a terminal stream (the gateway's
/// `UPLINK` face; the poll drains it against the domain's input
/// validation).
///
/// # Errors
///
/// The transport refusal, or the domain's budget/unknown-stream arm.
pub fn deposit_uplink(
    services: &dyn Services,
    stream_id: &str,
    item: &Value,
) -> Result<(), String> {
    services.call(
        terminals_wire::SERVICE_NAME,
        terminals_wire::METHOD_ATTACH_POLL,
        // The uplink deposits ride the attach generation's queue; the
        // poll drain consumes them per tick.
        &json!({ "streamId": stream_id, "deposit": item }),
    )?;
    Ok(())
}
