// Rust guideline compliant 2026-12-30
//! The goal tool body wire protocol (coded error family preserved).

use serde_json::{Value, json};

use super::BuiltinTools;

impl BuiltinTools {
    /// Serves one goal tool body: decodes the execution frame, runs
    /// the goal body, and maps the outcome onto the wire body protocol
    /// (the coded error family keeps its code).
    pub(super) fn serve_goal_body(
        &self,
        body: impl Fn(
            &crate::goal_service::Goals,
            Value,
            Option<&str>,
        ) -> Result<Value, crate::tools::BodyError>,
        call: &Value,
    ) -> Result<Vec<u8>, String> {
        let agent = call.get("agent").and_then(Value::as_str);
        let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
        match body(&self.goals, arguments, agent) {
            Ok(value) => serde_json::to_vec(&json!({ "value": value }))
                .map_err(|error| format!("body reply encode failed: {error}")),
            Err(error) => {
                let body = match error.code {
                    Some(code) => {
                        json!({ "error": { "code": code, "message": error.message, "name": error.name } })
                    }
                    None => json!({ "error": { "message": error.message, "name": error.name } }),
                };
                serde_json::to_vec(&body)
                    .map_err(|error| format!("body error encode failed: {error}"))
            }
        }
    }
}
