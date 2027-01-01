//! The outbound host seam behind a testable trait.

use std::sync::Arc;

use serde_json::Value;

use fr_host_link::HostLink;

/// The cross-plugin calls this activation needs.
pub trait Seam: Send + Sync + std::fmt::Debug {
    /// One synchronous service call.
    ///
    /// # Errors
    ///
    /// Returns the host refusal or reply decode text.
    fn require(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String>;

    /// Grants one committed target activation access to a service this
    /// activation provides.
    ///
    /// # Errors
    ///
    /// Returns the host refusal text.
    fn grant(&self, target: &str, granted: &str) -> Result<(), String>;

    /// Whether this activation is still live.
    fn activation_alive(&self) -> bool;
}

/// The production seam over one copied host vtable.
#[derive(Debug, Clone, Copy)]
pub struct HostSeam {
    link: HostLink,
}

impl HostSeam {
    /// Wraps one copied host vtable.
    #[must_use]
    pub const fn new(link: HostLink) -> Self {
        Self { link }
    }
}

impl Seam for HostSeam {
    fn require(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
        let bytes = serde_json::to_vec(payload)
            .map_err(|error| format!("{service}.{method} payload encode failed: {error}"))?;
        let reply = self.link.require(service, method, &bytes)?;
        if reply.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&reply)
            .map_err(|error| format!("{service}.{method} reply decode failed: {error}"))
    }

    fn grant(&self, target: &str, granted: &str) -> Result<(), String> {
        self.link.grant(target, granted)
    }

    fn activation_alive(&self) -> bool {
        self.link
            .self_activation()
            .and_then(|id| self.link.activation_alive(id))
            .is_none_or(|alive| alive)
    }
}

impl<T: Seam + ?Sized> Seam for Arc<T> {
    fn require(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
        (**self).require(service, method, payload)
    }

    fn grant(&self, target: &str, granted: &str) -> Result<(), String> {
        (**self).grant(target, granted)
    }

    fn activation_alive(&self) -> bool {
        (**self).activation_alive()
    }
}
