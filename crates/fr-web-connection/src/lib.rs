// Rust guideline compliant 2026-11-23
//! M5 Web connection: trust fence / launch-token auth / peer lifecycle / /api
//! bridge (appendix v3 §4/§9.1 B-case row 2).
//!
//! The W1-b slice lands the security faces: the Host/Origin trust fence, the
//! launch-token + HMAC cookie auth (v1 browser / v2 API, scheme-scoped), the
//! Peer table (/connect 302, one-socket cleanup right, release-disposes), and
//! the buffered/streaming bridge limits the carrier enforces. Every face is a
//! pure function or a small state machine; the carrier (fr-web) calls them
//! through endpoint one direction, never the reverse (dylib instance
//! reentrancy).

pub mod auth;
pub mod authority;
pub mod bridge;
pub mod peer;
pub mod plugin_shell;

/// Reads a dylib's declared row config out of its setup document.
///
/// Accepts either the boot-facts shape (the entry row's `entryConfig`) or a
/// bare row document — the fr-web `row_section` twin. The connection row
/// receives its own config this way (only the entry row gets the host facts
/// relay).
#[must_use]
pub fn config_section(document: &serde_json::Value) -> &serde_json::Value {
    if document.get("app").is_some() {
        document
            .get("entryConfig")
            .filter(|section| !section.is_null())
            .unwrap_or(&serde_json::Value::Null)
    } else {
        document
    }
}
pub mod service;
