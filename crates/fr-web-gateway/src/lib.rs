// Rust guideline compliant 2026-11-23
//! M5 Web gateway: the `/api/remote.mux` protocol surface and `$events`
//! (appendix v3 §6/§9.1 B-case row 3).
//!
//! The carrier (`fr-web`) owns every socket; the gateway owns the protocol state
//! machine. One `call` folds one inbound text frame into [`mux::MuxState`] (or
//! the [`events::EventHub`] for `$events`) and answers the downlink frames the
//! carrier must write plus an optional close instruction. The schema gate
//! ([`schema_gate`]) validates the exact named arguments through `fr-schema`,
//! and [`access`] runs the access decision point before any lookup resolves.
//! The unary RPC seat ([`rpc`]) adds the `/api` envelope + schema + access +
//! aggregate dispatch bridge (REQ-FR-WEB-RPC). [`streams`] holds the per-stream
//! downlink queues a stream endpoint's live tail and the process-local assistant
//! fold (REQ-FR-WEB-SESSION-STREAM).

pub mod access;
pub mod events;
pub mod frames;
pub mod mux;
pub mod plugin_shell;
pub mod resource_reader;
pub mod rpc;
pub mod schema_gate;
pub mod streams;
pub mod wire_faces;

pub use frames::{
    CLOSE_BINARY, CLOSE_INVALID, ClientFrame, REASON_BINARY, REASON_INVALID, RemoteStreamFailure,
    ServerFrame, parse_client_frame, parse_server_frame,
};
pub use mux::{DEFAULT_STREAM_INBOX_BYTES, FeedOutcome, MuxState};
pub use schema_gate::{EndpointDescriptor, Mode, WireSchema, validate_arguments};
