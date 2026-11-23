// Rust guideline compliant 2026-11-23
//! The RFC6455 frame limits (appendix v3 §3 protocol hardening).
//!
//! The W1-c mux protocol drives the message loop; W1-a owns the limits the
//! socket enforces, so a client that declares an oversized frame or message is
//! closed (1009, message too big) instead of allocating without bound.

/// The frame and message ceilings one upgraded socket enforces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WsLimits {
    /// The maximum payload of one incoming frame.
    pub max_frame_bytes: usize,
    /// The maximum size of one incoming message (across fragments).
    pub max_message_bytes: usize,
}

impl WsLimits {
    /// The defaults (16 MiB frames, 64 MiB messages: the tungstenite defaults
    /// the appendix pins).
    pub const DEFAULT: Self = Self {
        max_frame_bytes: 16 * 1024 * 1024,
        max_message_bytes: 64 * 1024 * 1024,
    };
}

impl Default for WsLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}
