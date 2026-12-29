// Rust guideline compliant 2026-11-29
//! The dynamic `sidechat:policy` section text endpoints (dsh
//! `client-ui-sidechat` host half's `registerSidechatPrompt`).

use serde_json::Value;

use super::{BuiltinTools, RETIREMENT_TEXT, SIDECHAT_POLICY_TEXT};

impl BuiltinTools {
    /// Serves one dynamic sidechat section text endpoint: the policy text
    /// while the assembling session is a side conversation (`origin:
    /// 'side'`), else empty; the replacement endpoint answers the
    /// retirement notice for a non-side session (dsh's assemble listener:
    /// `section.replacement = section.text === '' ? RETIREMENT_TEXT : ''`).
    pub(super) fn serve_sidechat_section_text(
        &self,
        request: &Value,
        replacement: bool,
    ) -> Result<Vec<u8>, String> {
        let session = request.get("sessionId").and_then(Value::as_str);
        let is_side = session.is_some_and(|session| {
            self.seams.session_origin(session).ok().flatten().as_deref() == Some("side")
        });
        let text = if replacement {
            if is_side { "" } else { RETIREMENT_TEXT }
        } else if is_side {
            SIDECHAT_POLICY_TEXT
        } else {
            ""
        };
        serde_json::to_vec(&text).map_err(|error| format!("section text encode failed: {error}"))
    }
}
