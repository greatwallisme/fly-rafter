// Rust guideline compliant 2026-11-23
//! M5 Web entry carrier: HTTP/1.1 + RFC6455 host + static assets + runtime glue (appendix v3 §3/§5/§9.1 B-case row 1).
//!
//! W1-a lands the httpd carrier (appendix v3 §3): bind validation and the URL
//! form, the route tables and endpoint registry, the index injection table,
//! TLS material loading, gzip negotiation, the static dist seat, and the
//! blocking listener with its protocol hardening. W1-b adds the connection
//! bridge; W1-c adds the `/api/remote.mux` WebSocket carrier half (the mux loop,
//! its heartbeat machine, and the raw-frame handoff to `fr-web-gateway`). The
//! RPC method faces land with their own slices (W1-d..W5), each under its own
//! seven-step contract.

pub mod addr;
pub mod cancel;
pub mod config;
pub mod connection_link;
pub mod documents;
pub mod endpoints;
pub mod gzip;
pub mod heartbeat;
pub mod http;
pub mod index_inject;
pub mod mux;
pub mod plugin_shell;
pub mod reply_body;
pub mod routes;
pub mod runtime_glue;
pub mod static_files;
pub mod stream;
pub mod tls;
pub mod web_startup;
pub mod ws;
