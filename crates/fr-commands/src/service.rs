// Rust guideline compliant 2026-11-09
//! The `commands` service face: describe, list, and execute over the
//! executor (the TUI's discovery and submission seams).

use serde_json::{Value, json};

use crate::execute::Executor;
use crate::types::CommandHost;

/// Shell metadata echo.
pub use fr_wire::services::commands::METHOD_DESCRIBE;
/// One parsed execution.
pub use fr_wire::services::commands::METHOD_EXECUTE;
/// The descriptor list.
pub use fr_wire::services::commands::METHOD_LIST;
/// The provided service name.
pub use fr_wire::services::commands::SERVICE_NAME;

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-commands";

/// Serves one method invocation.
///
/// # Errors
///
/// The decode refusal, a thrown handler's message, or the persistence
/// refusal.
pub fn serve(
    executor: &Executor,
    host: &dyn CommandHost,
    method: u32,
    payload: &[u8],
) -> Result<Vec<u8>, String> {
    match method {
        METHOD_DESCRIBE => Ok(json!({
            "name": PLUGIN_NAME,
            "service": SERVICE_NAME,
            "abiVersion": dougong_abi::ABI_VERSION,
        })
        .to_string()
        .into_bytes()),
        METHOD_LIST => {
            let request = optional_object(payload, "list")?;
            let agent = request.get("agent").and_then(Value::as_str).unwrap_or("");
            let commands = executor.registry().list(agent);
            Ok(json!({ "commands": commands }).to_string().into_bytes())
        }
        METHOD_EXECUTE => {
            let request = optional_object(payload, "execute")?;
            let agent = request
                .get("agent")
                .and_then(Value::as_str)
                .ok_or_else(|| "commands execute requires an agent".to_owned())?;
            let raw_input = request
                .get("rawInput")
                .and_then(Value::as_str)
                .ok_or_else(|| "commands execute requires rawInput".to_owned())?;
            let attachments: Vec<Value> = request
                .get("attachments")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            match executor.execute(host, agent, raw_input, &attachments)? {
                Some(execution) => Ok(json!({
                    "matched": true,
                    "commandId": execution.command_id,
                    "result": execution.result,
                })
                .to_string()
                .into_bytes()),
                None => Ok(json!({ "matched": false }).to_string().into_bytes()),
            }
        }
        other => Err(format!("unknown commands method {other}")),
    }
}

/// Decodes an optional JSON-object payload (empty bytes and `null` both
/// mean the empty object).
fn optional_object(payload: &[u8], face: &str) -> Result<Value, String> {
    if payload.is_empty() {
        return Ok(json!({}));
    }
    let value: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("commands {face} payload must be JSON: {error}"))?;
    if value.is_null() {
        return Ok(json!({}));
    }
    if !value.is_object() {
        return Err(format!("commands {face} payload must be an object"));
    }
    Ok(value)
}
