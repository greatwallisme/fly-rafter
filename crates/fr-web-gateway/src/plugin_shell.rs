// Rust guideline compliant 2026-11-23
//! The C-ABI dylib plugin shell for `fr-web-gateway` (appendix v3 §6/§9.1 B-case
//! row 3).
//!
//! The artifact provides `typertGateway`, statically injects `webServer`,
//! `connection` and `remoteAccess`, and serves one protocol state machine. The
//! carrier owns every socket: it hands this shell one text frame per call
//! (`mux-frame`) and the shell answers the downlink frames plus an optional
//! close instruction. `$events` opens, event broadcasts, `$events/result` and
//! `hasLiveClient` ride sibling selectors; the descriptor registry and the event
//! source registry are the registration faces W1-d and the assembly fill.

mod activation;
use activation::CONTROL_ENDPOINT;
pub use activation::{
    DEFAULT_HEARTBEAT_INTERVAL_MS, DOUGONG_PLUGIN_EXPORTS, INJECTED_SERVICES,
    METHOD_BROADCAST_EVENT, METHOD_DESCRIBE, METHOD_EVENT_RESULT, METHOD_HAS_LIVE_CLIENT,
    METHOD_MUX_CLOSE, METHOD_MUX_CONFIG, METHOD_MUX_FRAME, METHOD_MUX_POLL,
    METHOD_REGISTER_ENDPOINT, METHOD_REGISTER_EVENTS, METHOD_RPC_DISPATCH, METHOD_START_WATERFALL,
    METHOD_TAKE_SETTLED, PLUGIN_NAME, PROVIDED_SERVICES, dispatch,
};
mod gateway_state;
pub use gateway_state::{ShellState, denied_reply};
use gateway_state::{
    ask_adapter, filter_control_baseline, prepare, session_allowed, stream_principal,
};
mod events;
use events::{
    EVENT_API_ATTACH, EVENT_ASSISTANT_STREAM, EVENT_BROADCAST_BASE, EVENT_PROJECTION_CHANGED,
    EVENT_SESSION_CREATED, EVENT_SESSION_DISPOSED, EVENT_SESSION_EVENT, broadcast_event,
    broadcast_event_name, broadcast_listened_event, descriptor_json, projection_changed,
    register_endpoint, register_events, serve_event_result, stream_event,
};
mod transport;
use transport::{
    MuxReply, encode_mux_reply, error_frame_reply, has_live_client, mux_close, mux_config,
    mux_frame, mux_poll, rpc_dispatch,
};
mod streams;
use streams::{
    attach_wait_settled, open_events, queue_emit_downlinks, start_waterfall, take_settled,
};

#[cfg(test)]
use activation::on_event;
#[cfg(test)]
use events::broadcast_listened_events;

#[cfg(test)]
mod tests;
