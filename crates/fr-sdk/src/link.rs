//! The cross-plugin seam: the copied host vtable behind a testable trait.
//!
//! Every `require` runs on a plugin-owned thread (request handlers, the
//! notify worker, the main thread) — never inside the `on_event`
//! foreign entry, which only enqueues.

use dougong_abi::{STATUS_CAPACITY, STATUS_OK, write_out};
use serde_json::Value;

use crate::wire::PLUGIN_NAME;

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

    /// Grants one committed target activation access to a service this
    /// plugin provides (the D31 registration primitive).
    ///
    /// # Errors
    ///
    /// Returns the host refusal text.
    fn grant(&self, target: &str, granted: &str) -> Result<(), String>;

    /// Whether this activation is still alive (the v8 liveness probe;
    /// scripts and inert fakes default to alive).
    fn activation_alive(&self) -> bool {
        true
    }
}

pub use fr_host_link::{HostLink, Vtable};

impl Link for HostLink {
    fn require(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
        let bytes = serde_json::to_vec(payload)
            .map_err(|error| format!("payload encode failed: {error}"))?;
        let reply = Self::require(self, service, method, &bytes)?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("{service} reply undecodable: {error}"))
    }

    fn emit(&self, event: &str, payload: &Value) {
        let bytes = serde_json::to_vec(payload).unwrap_or_default();
        let _ = Self::emit(self, event, &bytes);
    }

    fn grant(&self, target: &str, granted: &str) -> Result<(), String> {
        Self::grant(self, target, granted)
    }

    fn activation_alive(&self) -> bool {
        Self::self_activation(self)
            .and_then(|id| Self::activation_alive(self, id))
            .is_none_or(|alive| alive)
    }
}

/// A scripted link for unit tests: records every call and answers from a
/// closure.
#[cfg(test)]
pub struct ScriptedLink {
    handler: ScriptedHandler,
    calls: std::sync::Mutex<Vec<(String, u32, Value)>>,
    emitted: std::sync::Mutex<Vec<(String, Value)>>,
    grants: std::sync::Mutex<Vec<(String, String)>>,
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
            grants: std::sync::Mutex::new(Vec::new()),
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

    /// The grants recorded so far (`(target, granted)` pairs).
    pub fn grants(&self) -> Vec<(String, String)> {
        crate::sync::lock(&self.grants).clone()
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

    fn grant(&self, target: &str, granted: &str) -> Result<(), String> {
        crate::sync::lock(&self.grants).push((target.to_owned(), granted.to_owned()));
        Ok(())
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
