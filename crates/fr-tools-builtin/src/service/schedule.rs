// Rust guideline compliant 2026-12-30
//! The Host schedule delivery-limits push (`builtin-tools#METHOD_SCHEDULE_LIMITS`).

use serde_json::{Value, json};

use super::BuiltinTools;

/// Method selector: the Host schedule service's delivery-limits push
/// (`{newSessionIntervalSeconds}` → `{updated: true}`), refreshing the
/// `schedule_create` registration's target description.
pub const METHOD_SCHEDULE_LIMITS: u32 = 932;

impl BuiltinTools {
    /// Refreshes `schedule_create`'s target description from the Host
    /// schedule service's effective `new`-target spacing (the schedule
    /// service pushes its limits after the activation grant).
    ///
    /// # Errors
    ///
    /// The missing interval or registry refusal text.
    pub(super) fn serve_schedule_limits(&self, request: &Value) -> Result<Value, String> {
        let seconds = request
            .get("newSessionIntervalSeconds")
            .and_then(Value::as_i64)
            .ok_or_else(|| {
                "schedule-limits payload requires newSessionIntervalSeconds".to_owned()
            })?;
        let link = self
            .schedule_link
            .as_ref()
            .ok_or_else(|| "schedule-limits requires the host link".to_owned())?;
        crate::plugin_shell::refresh_schedule_create(link, seconds)
            .ok_or_else(|| "schedule_create refresh refused".to_owned())?;
        Ok(json!({ "updated": true }))
    }
}
