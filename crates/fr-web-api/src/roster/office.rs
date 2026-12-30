// Rust guideline compliant 2026-12-30
//! The `officeKit` roster face (dsh `@deepseek-ai/dsh-office-kit` 1:1):
//! the `render` and `generation` Remote methods over the `officeKit`
//! service.
//!
//! The preview path is authorized through the Session's ordinary
//! filesystem read authority before the provider reads it; the provider's
//! classified failure is projected onto the structured body the fr web
//! client reads (the existing fr fail-closed envelope).

use fr_wire::services::{fs, office_kit as wire};
use serde_json::{Value, json};

use fr_wire::web_rpc::{RpcError, RpcResult};

use crate::services::Services;

/// Dispatches one `officeKit/*` call, answering `Some` when this namespace
/// owns it and `None` otherwise.
#[must_use]
pub fn office_dispatch(services: &dyn Services, method: &str, args: &Value) -> Option<RpcResult> {
    match method {
        "render" => {
            for field in ["workspaceFileScope", "path", "priority"] {
                if args.get(field).is_none() {
                    return Some(crate::session::bad_request(format!(
                        "officeKit.render requires the {field} field"
                    )));
                }
            }
            Some(render(services, args))
        }
        "generation" => Some(call(services, wire::METHOD_GENERATION, &json!({}))),
        _ => None,
    }
}

/// The `render` arm: authorize the source read, then ask the provider for
/// the PDF preview.
fn render(services: &dyn Services, args: &Value) -> RpcResult {
    let priority = args
        .get("priority")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if priority != "foreground" && priority != "background" && priority != "interactive" {
        return RpcResult::failure(RpcError::new(
            fr_wire::web_rpc::CODE_BAD_REQUEST,
            "priority must be \"foreground\" or \"background\" (or legacy \"interactive\")",
            json!({}),
        ));
    }
    let path = args.get("path").and_then(Value::as_str).unwrap_or_default();
    if path.is_empty() {
        return RpcResult::failure(RpcError::new(
            fr_wire::web_rpc::CODE_BAD_REQUEST,
            "path must be a non-empty string",
            json!({}),
        ));
    }
    let cwd = match super::resolve_scope(services, args) {
        Ok(cwd) => cwd,
        Err(result) => return result,
    };
    let absolute = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("{}/{}", cwd.trim_end_matches('/'), path)
    };
    let target = match super::fs_target(services, &absolute) {
        Ok(target) => target,
        Err(result) => return result,
    };
    // authorizeContent: read one byte through the fs face.
    let target_doc = json!({
        "target_key": target.target_key,
        "display_path": target.display_path,
    });
    match services.call(
        fs::SERVICE_NAME,
        fs::METHOD_READ_BYTE_RANGE,
        &json!({ "target": target_doc, "offset": 0, "length": 1 }),
    ) {
        Ok(reply) => {
            if let Some(error) = reply.get("error") {
                return fs_error(error, path);
            }
        }
        Err(error) => return super::transport(error),
    }
    let info = match services.fs_stat(&target) {
        Ok(Ok(info)) => info,
        Ok(Err(code)) => {
            return RpcResult::failure(RpcError::new(
                fr_wire::web_rpc::CODE_INTERNAL,
                code,
                json!({ "path": path }),
            ));
        }
        Err(error) => return super::transport(error),
    };
    if info.kind != "file" {
        return RpcResult::failure(RpcError::new(
            "workspace-file/not-regular-file",
            format!("\"{path}\" is a {}", info.kind),
            json!({ "path": path, "kind": info.kind }),
        ));
    }
    let payload = json!({
        "path": target.display_path,
        "priority": priority,
        "version": info.version,
        "bytes": info.size,
    });
    match services.call(wire::SERVICE_NAME, wire::METHOD_RENDER, &payload) {
        Ok(reply) => {
            if let Some(error) = reply.get("error") {
                let code = error
                    .get("code")
                    .and_then(Value::as_str)
                    .unwrap_or("unavailable");
                let message = error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("Office rendering is unavailable.");
                return RpcResult::value(json!({
                    "ok": false,
                    "error": { "code": code, "message": message },
                }));
            }
            RpcResult::value(reply)
        }
        Err(error) => RpcResult::failure(RpcError::new(
            fr_wire::web_rpc::CODE_INTERNAL,
            error,
            json!({}),
        )),
    }
}

/// Maps one fs body error onto the workspace-file codes.
fn fs_error(error: &Value, path: &str) -> RpcResult {
    let code = error
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match code {
        "FS_NOT_FOUND" => RpcResult::failure(RpcError::new(
            "workspace-file/not-found",
            format!("\"{path}\" does not exist"),
            json!({ "path": path }),
        )),
        "FS_NOT_REGULAR_FILE" => RpcResult::failure(RpcError::new(
            "workspace-file/not-regular-file",
            format!("\"{path}\" is not a regular file"),
            json!({ "path": path, "kind": "other" }),
        )),
        _ => RpcResult::failure(RpcError::new(
            fr_wire::web_rpc::CODE_INTERNAL,
            message,
            json!({ "path": path }),
        )),
    }
}

/// Calls one office face and maps only the transport refusal.
fn call(services: &dyn Services, wire_method: u32, args: &Value) -> RpcResult {
    match services.call(wire::SERVICE_NAME, wire_method, args) {
        Ok(reply) => RpcResult::value(reply),
        Err(error) => RpcResult::failure(RpcError::new(
            fr_wire::web_rpc::CODE_INTERNAL,
            error,
            json!({}),
        )),
    }
}
