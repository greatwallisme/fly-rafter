//! The static loader descriptor (provide/inject/listen) as JSON.

use serde_json::json;

use super::{
    EV_PRE_STEP, EV_SESSION_DISPOSED, EV_STATUS, INJECTED_SERVICES, PLUGIN_NAME, PROVIDED_SERVICES,
};

/// The static descriptor the loader consumes.
pub(super) fn descriptor_json() -> String {
    json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": PROVIDED_SERVICES,
        "inject": INJECTED_SERVICES,
        // The two listeners: a disposed session's scoped persistent-shell
        // overlay dies with its agent scope (the dsh mounted subtree's
        // effect teardown); the pre-step waterfall bridges the plan-mode
        // owner's boundary flush and narration without holding the fs
        // provider's instance lock across downstream listeners.
        "listen": {
            "session/disposed": i64::from(EV_SESSION_DISPOSED),
            "agent/pre-step": i64::from(EV_PRE_STEP),
            "agent/status": i64::from(EV_STATUS),
        },
    })
    .to_string()
}
