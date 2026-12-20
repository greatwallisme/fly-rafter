// Rust guideline compliant 2026-12-19
//! Helpers provider plugins use to consume the `'ssh'` service over the
//! dynamic channel (the fr structural carrier for dsh providers calling
//! `ctx.ssh.request` / `ctx.ssh.connectStream` in-process).

use std::time::{Duration, Instant};

use fr_wire::services::ssh as ssh_wire;
use serde_json::{Value, json};

use crate::connection::StreamAddress;
use crate::protocol::RpcError;
use crate::schemas::StreamEndpoint;

/// One synchronous cross-plugin service call (the host vtable `require`
/// arm wrapped by each consumer plugin).
pub trait ServiceCaller {
    /// Calls `service.method` with the JSON payload bytes and returns the
    /// reply bytes.
    ///
    /// # Errors
    ///
    /// Returns the status/transport failure as an [`RpcError`].
    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, RpcError>;
}

/// Decodes one JSON reply, turning a `{error}` document into an
/// [`RpcError`].
///
/// # Errors
///
/// Returns decode or explicit error-body failures.
pub fn decode_reply(bytes: &[u8]) -> Result<Value, RpcError> {
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|error| RpcError::new(format!("service reply decode failed: {error}")))?;
    if let Some(error) = value.get("error") {
        if let Some(object) = error.as_object() {
            let message = object
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("service operation failed")
                .to_owned();
            let name = object
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Error")
                .to_owned();
            let code = object
                .get("code")
                .and_then(Value::as_str)
                .map(str::to_owned);
            return Err(RpcError::named(name, message, code));
        }
        let message = error
            .as_str()
            .map_or_else(|| error.to_string(), str::to_owned);
        return Err(RpcError::new(message));
    }
    Ok(value)
}

/// Calls one service method with a JSON document and decodes the reply.
///
/// # Errors
///
/// Returns encode/call/decode failures.
pub fn call_json(
    caller: &impl ServiceCaller,
    service: &str,
    method: u32,
    payload: &Value,
) -> Result<Value, RpcError> {
    let bytes = serde_json::to_vec(payload)
        .map_err(|error| RpcError::new(format!("service payload encode failed: {error}")))?;
    let reply = caller.require(service, method, &bytes)?;
    decode_reply(&reply)
}

fn decode_ssh_error(value: &Value) -> RpcError {
    let message = value
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("SSH helper operation failed")
        .to_owned();
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("Error")
        .to_owned();
    let code = value.get("code").and_then(Value::as_str).map(str::to_owned);
    RpcError::named(name, message, code)
}

/// Sends one helper operation through the `'ssh'` service and blocks on its
/// bounded poll loop. Long observations (`wait = true`) have no
/// administrative deadline.
///
/// # Errors
///
/// Returns the remote operation error or the transport/closed failure.
pub fn ssh_request(
    caller: &impl ServiceCaller,
    method: &str,
    params: &Value,
    wait: bool,
) -> Result<Value, RpcError> {
    let started = call_json(
        caller,
        ssh_wire::SERVICE_NAME,
        ssh_wire::METHOD_REQUEST_START,
        &json!({ "method": method, "params": params, "wait": wait }),
    )?;
    let id = started
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::new("ssh request-start reply requires id"))?
        .to_owned();
    let deadline = if wait {
        None
    } else {
        // The ssh plugin worker owns the configured deadline; the poll loop
        // is bounded by a generous synthesised ceiling only to avoid an
        // infinite spin if the plugin unexpectedly disappears.
        Some(Instant::now() + Duration::from_hours(24))
    };
    loop {
        let reply = call_json(
            caller,
            ssh_wire::SERVICE_NAME,
            ssh_wire::METHOD_REQUEST_POLL,
            &json!({ "id": id }),
        )?;
        match reply.get("status").and_then(Value::as_str) {
            Some("pending") => {
                if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    let _ignored = call_json(
                        caller,
                        ssh_wire::SERVICE_NAME,
                        ssh_wire::METHOD_REQUEST_CANCEL,
                        &json!({ "id": id }),
                    );
                    return Err(RpcError::new(
                        "SSH operation cancelled; a completed remote mutation is not rolled back",
                    ));
                }
                let _outcome = fr_timeout::WaitToken::new().wait_for(Duration::from_millis(5));
            }
            Some("done") => return Ok(reply.get("value").cloned().unwrap_or(Value::Null)),
            Some("error") => {
                return Err(reply.get("error").map_or_else(
                    || RpcError::new("SSH helper operation failed"),
                    decode_ssh_error,
                ));
            }
            other => {
                return Err(RpcError::new(format!(
                    "ssh poll returned an unknown status {other:?}"
                )));
            }
        }
    }
}

/// Prepares one authenticated stream forwarding address through the `'ssh'`
/// service.
///
/// # Errors
///
/// Returns validation or forwarding failures.
pub fn prepare_stream(
    caller: &impl ServiceCaller,
    endpoint: &StreamEndpoint,
) -> Result<StreamAddress, RpcError> {
    let reply = call_json(
        caller,
        ssh_wire::SERVICE_NAME,
        ssh_wire::METHOD_STREAM_ADDRESS,
        &json!({ "path": endpoint.path, "capability": endpoint.capability }),
    )?;
    let path = reply
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::new("ssh stream-address reply requires path"))?
        .to_owned();
    let token = reply
        .get("token")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::new("ssh stream-address reply requires token"))?
        .to_owned();
    Ok(StreamAddress { path, token })
}

/// Releases one stream forwarding reservation through the `'ssh'` service.
pub fn release_stream(caller: &impl ServiceCaller, token: &str) {
    let _ignored = call_json(
        caller,
        ssh_wire::SERVICE_NAME,
        ssh_wire::METHOD_STREAM_RELEASE,
        &json!({ "token": token }),
    );
}

/// Reads the verified helper hello through the `'ssh'` service.
///
/// # Errors
///
/// Returns the ssh service failure.
pub fn hello(caller: &impl ServiceCaller) -> Result<Value, RpcError> {
    call_json(
        caller,
        ssh_wire::SERVICE_NAME,
        ssh_wire::METHOD_HELLO,
        &json!({}),
    )
}
