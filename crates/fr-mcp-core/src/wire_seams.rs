// Rust guideline compliant 2026-11-10
//! The production [`ConnSeams`] over one copied host vtable, shared by
//! the per-server connection plugin and the runtime mount manager
//! (2026-11-10 Q11A).
//!
//! One growable `require` per call (the fr-mcp-resources `Outbound`
//! judgment).

use std::collections::BTreeMap;
use std::sync::Arc;

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_OK};
use fr_net::http::{Fetch, UreqFetch};
use fr_wire::services::{mcp_resources, system_prompt, tools};
use serde_json::{Value, json};

use crate::connection::ConnSeams;
use crate::protocol::{HttpTransport, StdioTransport};

/// The dsh `MCP_SERVERS` section order (`orders.ts` verbatim).
const SECTION_ORDER: f64 = 3100.0;

/// The documented host out-buffer ceiling (16 MiB; the fr-mcp-resources
/// `Outbound` judgment).
const MAX_REPLY_CAPACITY: usize = 16 * 1024 * 1024;

/// The copied vtable behind a Send/Sync wrapper (the
/// fr-mcp-resources `Outbound` judgment: the host contract keeps the
/// copied entries callable from any plugin thread until this
/// activation's teardown returns).
#[derive(Debug, Clone, Copy)]
struct CopiedVtable(HostExports);

// SAFETY: the copied vtable targets host code in the mapped host
// binary; the host v3 contract keeps every entry callable from any
// plugin-owned thread until this activation's teardown returns, which
// is exactly the window the connection's supervisor thread uses it in.
unsafe impl Send for CopiedVtable {}
// SAFETY: same reasoning as `Send` — the entries are plain functions
// over the opaque activation token, synchronized by the host-side
// per-instance lock.
unsafe impl Sync for CopiedVtable {}

/// The production [`ConnSeams`] over the copied vtable (the
/// fr-mcp-resources `Outbound` pattern: one growable require per call).
#[derive(Debug, Clone, Copy)]
pub struct WireSeams {
    /// The vtable copied at setup.
    vtable: CopiedVtable,
}

impl WireSeams {
    /// Wraps the vtable copied at setup.
    #[must_use]
    pub const fn new(host: HostExports) -> Self {
        Self {
            vtable: CopiedVtable(host),
        }
    }
}

impl WireSeams {
    /// Performs one synchronous cross-plugin call with the growable
    /// out-buffer protocol; the refusal text is the detail document's
    /// `message` when present, else the raw best-effort bytes.
    fn require(&self, service: &str, method: u32, body: &[u8]) -> Result<Vec<u8>, String> {
        let mut buffer = vec![0_u8; fr_wire::outbound::INITIAL_REPLY_CAPACITY];
        loop {
            let mut written: usize = 0;
            let vtable = self.vtable.0;
            // SAFETY: the copied vtable is live for the activation; the
            // call runs with an empty foreign stack on this thread (no
            // reentrancy into the caller instance).
            let status = unsafe {
                (vtable.require)(
                    vtable.host_handle,
                    service.as_ptr(),
                    service.len(),
                    method,
                    body.as_ptr(),
                    body.len(),
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &raw mut written,
                )
            };
            if status == STATUS_CAPACITY {
                if buffer.len() >= MAX_REPLY_CAPACITY {
                    return Err(format!("{service} reply exceeded the out-buffer ceiling"));
                }
                buffer.resize(buffer.len() * 2, 0);
                continue;
            }
            let reply = buffer[..written.min(buffer.len())].to_vec();
            return match status {
                STATUS_OK => Ok(reply),
                _ => Err(message_of(&reply)),
            };
        }
    }
}

impl ConnSeams for WireSeams {
    fn register_tool(&self, registration: &Value, scope: Option<&str>) -> Result<String, String> {
        let mut registration = registration.clone();
        if let Some(scope) = scope {
            registration["agent"] = json!(scope);
        }
        let body = serde_json::to_vec(&registration)
            .map_err(|error| format!("tool registration encode failed: {error}"))?;
        let reply = self.require(tools::SERVICE_NAME, tools::METHOD_REGISTER, &body)?;
        let reply: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("tool registration reply undecodable: {error}"))?;
        reply
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "tool registration reply lacks id".to_owned())
    }

    fn unregister_tool(&self, id: &str) -> Result<(), String> {
        let body = serde_json::to_vec(&json!({ "id": id }))
            .map_err(|error| format!("tool unregister encode failed: {error}"))?;
        self.require(tools::SERVICE_NAME, tools::METHOD_UNREGISTER, &body)
            .map(|_| ())
    }

    fn hub_register(&self, server: &str, scope: Option<&str>) -> Result<(u32, u32, u32), String> {
        let mut body = json!({ "server": server });
        if let Some(scope) = scope {
            body["sessionId"] = json!(scope);
        }
        let body = serde_json::to_vec(&body)
            .map_err(|error| format!("hub registration encode failed: {error}"))?;
        let reply = self.require(
            mcp_resources::SERVICE_NAME,
            mcp_resources::METHOD_REGISTER,
            &body,
        )?;
        let reply: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("hub registration reply undecodable: {error}"))?;
        let method = |field: &str| -> Result<u32, String> {
            reply
                .get(field)
                .and_then(Value::as_u64)
                .ok_or_else(|| format!("hub registration reply lacks {field}"))
                .and_then(|value| {
                    u32::try_from(value).map_err(|error| format!("{field} out of range: {error}"))
                })
        };
        Ok((
            method("executeMethod")?,
            method("renderMethod")?,
            method("projectMethod")?,
        ))
    }

    fn hub_unregister(&self, server: &str, scope: Option<&str>) -> Result<(), String> {
        let mut body = json!({ "server": server });
        if let Some(scope) = scope {
            body["sessionId"] = json!(scope);
        }
        let body = serde_json::to_vec(&body)
            .map_err(|error| format!("hub withdrawal encode failed: {error}"))?;
        self.require(
            mcp_resources::SERVICE_NAME,
            mcp_resources::METHOD_UNREGISTER,
            &body,
        )
        .map(|_| ())
    }

    fn register_section(
        &self,
        server: &str,
        text: &str,
        scope: Option<&str>,
    ) -> Result<(), String> {
        let mut body = json!({
            "name": section_name(server),
            "order": SECTION_ORDER,
            "text": text,
            "interpolate": false,
        });
        if let Some(scope) = scope {
            body["sessionId"] = json!(scope);
        }
        let body = serde_json::to_vec(&body)
            .map_err(|error| format!("section registration encode failed: {error}"))?;
        self.require(
            system_prompt::SERVICE_NAME,
            system_prompt::METHOD_REGISTER_SECTION,
            &body,
        )
        .map(|_| ())
    }

    fn unregister_section(&self, server: &str, scope: Option<&str>) -> Result<(), String> {
        // `kind` is a required field of the system-prompt unregister
        // request (fr-system-prompt/src/service.rs `UnregisterRequest`):
        // omitting it fails the decode and the `mcp:<server>` section
        // outlives its connection.
        let mut body = json!({ "kind": "section", "name": section_name(server) });
        if let Some(scope) = scope {
            body["sessionId"] = json!(scope);
        }
        let body = serde_json::to_vec(&body)
            .map_err(|error| format!("section withdrawal encode failed: {error}"))?;
        self.require(
            system_prompt::SERVICE_NAME,
            system_prompt::METHOD_UNREGISTER,
            &body,
        )
        .map(|_| ())
    }

    fn spawn_stdio(
        &self,
        command: &str,
        args: &[String],
        env: &std::collections::HashMap<String, String>,
        cwd: Option<&str>,
        label: &str,
    ) -> Result<Arc<dyn crate::protocol::Transport>, String> {
        let transport: Arc<StdioTransport> = StdioTransport::spawn(command, args, env, cwd, label)
            .map_err(|error| error.to_string())?;
        Ok(transport)
    }

    fn save_image(&self, input: &Value) -> Result<Value, String> {
        let body = serde_json::to_vec(input)
            .map_err(|error| format!("save-image encode failed: {error}"))?;
        let reply = self.require(
            fr_wire::services::attachments::SERVICE_NAME,
            fr_wire::services::attachments::METHOD_SAVE_IMAGE,
            &body,
        )?;
        serde_json::from_slice(&reply).map_err(|error| format!("save-image decode failed: {error}"))
    }

    fn abort_state(&self, token: u64) -> (bool, Option<String>) {
        let body = serde_json::to_vec(&json!({ "token": token })).unwrap_or_default();
        let Ok(reply) = self.require(tools::SERVICE_NAME, tools::METHOD_ABORT_STATE, &body) else {
            // An unreachable probe is the "not canceled" arm: the request
            // still has its own deadline, so a missing tools face degrades
            // to the timeout semantics rather than failing the call.
            return (false, None);
        };
        let Ok(doc) = serde_json::from_slice::<Value>(&reply) else {
            return (false, None);
        };
        (
            doc.get("aborted").and_then(Value::as_bool).unwrap_or(false),
            doc.get("timeout_code")
                .and_then(Value::as_str)
                .map(str::to_owned),
        )
    }

    fn resolve_model_info(&self, provider: &str, model: &str) -> Result<Value, String> {
        let body = serde_json::to_vec(&json!({ "provider": provider, "model": model }))
            .map_err(|error| format!("resolve-model-info encode failed: {error}"))?;
        let reply = self.require(
            fr_wire::services::llm::SERVICE_NAME,
            fr_wire::services::llm::METHOD_RESOLVE_MODEL_INFO,
            &body,
        )?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("resolve-model-info decode failed: {error}"))
    }

    fn open_http(
        &self,
        url: &str,
        headers: &BTreeMap<String, String>,
    ) -> Result<Arc<dyn crate::protocol::Transport>, String> {
        let headers: Vec<(String, String)> = headers
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        // The transport's fetch factory builds each request's backend
        // with that request's deadline as the read window: a stalled
        // read surfaces at the window instead of blocking forever, and
        // the window can never outlive the deadline it serves (the
        // SSE-gap judgment keeps the default backend windowless; the
        // MCP per-call deadline is exactly the caller that owns a
        // window).
        let transport: Arc<dyn crate::protocol::Transport> = HttpTransport::new(
            url.to_owned(),
            headers,
            Arc::new(|window| -> Arc<dyn Fetch> { Arc::new(UreqFetch::with_read_window(window)) }),
        );
        Ok(transport)
    }
}

/// The `mcp:<server>` section name (dsh `server-context.ts` verbatim).
fn section_name(server: &str) -> String {
    format!("mcp:{server}")
}

/// Extracts the refusal text from one detail document (the
/// `{"code","message"}` shape when it parses, else the raw bytes).
fn message_of(detail: &[u8]) -> String {
    serde_json::from_slice::<Value>(detail)
        .ok()
        .and_then(|value| {
            value
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| String::from_utf8_lossy(detail).into_owned())
}

#[cfg(test)]
mod tests {
    use std::os::raw::c_void;
    use std::sync::Mutex;

    use dougong_abi::{HostExports, STATUS_OK};
    use serde_json::{Value, json};

    use super::WireSeams;
    use crate::connection::ConnSeams;

    /// One recorded `require` call: `(service, method, body)`.
    type RequireLog = Mutex<Vec<(String, u32, Value)>>;

    unsafe extern "C" fn recording_require(
        host: *mut c_void,
        service: *const u8,
        service_len: usize,
        method: u32,
        in_data: *const u8,
        in_len: usize,
        out_buf: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the vtable was built with this log's address.
        let log = unsafe { &*(host.cast::<RequireLog>()) };
        // SAFETY: the host passes `service_len` live bytes at `service`.
        let service = unsafe { std::slice::from_raw_parts(service, service_len) };
        // SAFETY: the host passes `in_len` live bytes at `in_data`.
        let body = unsafe { std::slice::from_raw_parts(in_data, in_len) };
        log.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((
                String::from_utf8_lossy(service).into_owned(),
                method,
                serde_json::from_slice(body).unwrap_or(Value::Null),
            ));
        let reply = b"{}";
        // SAFETY: the host out-buffer contract provides `cap` writable
        // bytes and a writable length slot.
        unsafe {
            std::ptr::copy_nonoverlapping(reply.as_ptr(), out_buf, reply.len());
            *out_len = reply.len();
        }
        let _ = cap;
        STATUS_OK
    }

    #[test]
    fn section_unregister_carries_the_required_kind_field() {
        // fr-system-prompt's `UnregisterRequest.kind` has no serde
        // default: a request without it fails the decode and the
        // `mcp:<server>` section outlives its connection. The seam must
        // send the section kind, and must scope it for a runtime mount.
        static LOG: std::sync::OnceLock<RequireLog> = std::sync::OnceLock::new();
        let log = LOG.get_or_init(|| Mutex::new(Vec::new()));
        log.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        let vtable = HostExports {
            host_handle: std::ptr::from_ref(log).cast_mut().cast::<c_void>(),
            require: recording_require,
            ..fr_wire::vtable::inert_host_exports()
        };
        let seams = WireSeams::new(vtable);
        seams
            .unregister_section("demo", Some("session-1"))
            .expect("the recording seam answers");
        let recorded = log
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let (service, method, body) = recorded.first().expect("one call").clone();
        assert_eq!(service, fr_wire::services::system_prompt::SERVICE_NAME);
        assert_eq!(method, fr_wire::services::system_prompt::METHOD_UNREGISTER);
        assert_eq!(
            body.get("kind"),
            Some(&json!("section")),
            "the unregister request carries the required kind: {body}"
        );
        assert_eq!(body.get("name"), Some(&json!("mcp:demo")));
        assert_eq!(body.get("sessionId"), Some(&json!("session-1")));
    }
}
