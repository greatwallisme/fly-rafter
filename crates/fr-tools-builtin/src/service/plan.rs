// Rust guideline compliant 2026-10-29
//! The dynamic plan-mode section text endpoints (`plan:policy` and
//! `plan:status`; dsh `PlanModeController`'s section text fns).

use serde_json::Value;

use super::BuiltinTools;

impl BuiltinTools {
    /// The plan section facts for one session: the logged projection state
    /// and any pending selection target (the dsh `planState` +
    /// `pendingIntents` reads).
    fn plan_section_facts(&self, session: &str) -> (Option<Value>, Option<bool>) {
        let state = self
            .interactions
            .plans
            .projection_state(session, crate::plan_mode::PROJECTION_KEY)
            .ok()
            .flatten();
        let pending = self
            .interactions
            .plan_controller
            .as_ref()
            .and_then(|controller| controller.pending_active(session));
        (state, pending)
    }

    /// Serves one dynamic plan section text endpoint: the deployment
    /// guidance renders only while plan mode is entered or pending for the
    /// assembling context's session; without a session the dsh arm returns
    /// empty. `status` selects the `plan:status` wording.
    pub(super) fn serve_plan_section_text(
        &self,
        request: &Value,
        status: bool,
    ) -> Result<Vec<u8>, String> {
        let session = request.get("sessionId").and_then(Value::as_str);
        let text = session.map_or_else(String::new, |session| {
            let (state, pending) = self.plan_section_facts(session);
            if status {
                crate::plan_mode::status_section_text(state.as_ref(), pending)
            } else {
                crate::plan_mode::policy_section_text(
                    state.as_ref(),
                    pending,
                    crate::catalog_gen::PLAN_MODE_SECTION_TEXT,
                )
            }
        });
        serde_json::to_vec(&text).map_err(|error| format!("section text encode failed: {error}"))
    }
}
