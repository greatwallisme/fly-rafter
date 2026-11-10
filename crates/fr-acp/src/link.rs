//! The cross-plugin seam: the copied host vtable behind a testable trait.
//!
//! Every `require` runs on a plugin-owned thread (request handlers, the
//! session workers, the main thread) — never inside the `on_event`
//! foreign entry, which only enqueues.

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_OK, write_out};
use serde_json::Value;

use crate::wire::PLUGIN_NAME;

/// The maximum host reply the require loop grows toward.
const MAX_REPLY_CAPACITY: usize = 16 * 1024 * 1024;

/// One cross-plugin call face.
pub trait Link: Send + Sync + std::fmt::Debug {
    /// Performs one synchronous service call; the failure text is the
    /// host's refusal detail.
    ///
    /// # Errors
    ///
    /// Returns the service refusal or the transport failure text.
    fn require(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String>;

    /// Publishes one fire-and-forget event.
    fn emit(&self, event: &str, payload: &Value);
}

/// The copied host vtable (the v3 contract keeps it callable from any
/// plugin-owned thread until this activation's teardown returns).
#[derive(Clone, Copy)]
pub struct Vtable(pub HostExports);

impl std::fmt::Debug for Vtable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Vtable").finish_non_exhaustive()
    }
}

// SAFETY: the copied vtable targets host code in the mapped host binary;
// the v3 contract keeps it callable from any plugin-owned thread until
// this activation's teardown returns.
unsafe impl Send for Vtable {}
// SAFETY: same reasoning as `Send`; entries synchronize per activation.
unsafe impl Sync for Vtable {}

/// The production link over one copied vtable.
#[derive(Debug, Clone, Copy)]
pub struct HostLink {
    /// The copied vtable.
    pub vtable: Vtable,
}

impl HostLink {
    /// Grants one committed target access to this face (the D31 entry).
    ///
    /// # Errors
    ///
    /// Returns the host status text on refusal.
    pub fn grant(&self, target_service: &str, granted_service: &str) -> Result<(), String> {
        // SAFETY: the copied vtable is live for the activation.
        let status = unsafe {
            (self.vtable.0.grant)(
                self.vtable.0.host_handle,
                target_service.as_ptr(),
                target_service.len(),
                granted_service.as_ptr(),
                granted_service.len(),
            )
        };
        if status == STATUS_OK {
            Ok(())
        } else {
            Err(format!(
                "grant {granted_service} to {target_service} failed with host status {status}"
            ))
        }
    }
}

impl Link for HostLink {
    fn require(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
        let bytes = serde_json::to_vec(payload)
            .map_err(|error| format!("payload encode failed: {error}"))?;
        let mut buffer = vec![0_u8; fr_wire::outbound::INITIAL_REPLY_CAPACITY];
        loop {
            let mut written: usize = 0;
            let vtable = self.vtable.0;
            // SAFETY: the copied vtable is live for the activation; the
            // call runs with an empty foreign stack on this thread.
            let status = unsafe {
                (vtable.require)(
                    vtable.host_handle,
                    service.as_ptr(),
                    service.len(),
                    method,
                    bytes.as_ptr(),
                    bytes.len(),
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
                STATUS_OK => serde_json::from_slice(&reply)
                    .map_err(|error| format!("{service} reply undecodable: {error}")),
                _ => Err(String::from_utf8_lossy(&reply).into_owned()),
            };
        }
    }

    fn emit(&self, event: &str, payload: &Value) {
        let bytes = serde_json::to_vec(payload).unwrap_or_default();
        // SAFETY: the copied vtable is live for the activation.
        unsafe {
            let _ = (self.vtable.0.emit)(
                self.vtable.0.host_handle,
                event.as_ptr(),
                event.len(),
                bytes.as_ptr(),
                bytes.len(),
            );
        }
    }
}

/// A scripted link for unit tests: records every call and answers from a
/// closure.
#[cfg(test)]
pub struct ScriptedLink {
    handler: ScriptedHandler,
    calls: std::sync::Mutex<Vec<(String, u32, Value)>>,
    emitted: std::sync::Mutex<Vec<(String, Value)>>,
}

/// The one scripted service handler.
#[cfg(test)]
type ScriptedHandler = Box<dyn Fn(&str, u32, &Value) -> Result<Value, String> + Send + Sync>;

#[cfg(test)]
impl ScriptedLink {
    /// Builds one scripted link.
    pub fn new(
        handler: impl Fn(&str, u32, &Value) -> Result<Value, String> + Send + Sync + 'static,
    ) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            handler: Box::new(handler),
            calls: std::sync::Mutex::new(Vec::new()),
            emitted: std::sync::Mutex::new(Vec::new()),
        })
    }

    /// The calls recorded so far.
    pub fn calls(&self) -> Vec<(String, u32, Value)> {
        crate::sync::lock(&self.calls).clone()
    }

    /// The emitted events recorded so far.
    pub fn emitted(&self) -> Vec<(String, Value)> {
        crate::sync::lock(&self.emitted).clone()
    }
}

#[cfg(test)]
impl std::fmt::Debug for ScriptedLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptedLink").finish_non_exhaustive()
    }
}

#[cfg(test)]
impl Link for ScriptedLink {
    fn require(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
        crate::sync::lock(&self.calls).push((service.to_owned(), method, payload.clone()));
        (self.handler)(service, method, payload)
    }

    fn emit(&self, event: &str, payload: &Value) {
        crate::sync::lock(&self.emitted).push((event.to_owned(), payload.clone()));
    }
}

/// Writes one plugin-name export buffer.
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
pub(crate) unsafe fn write_plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host buffer contract.
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}
