// Rust guideline compliant 2026-11-23
//! M5 Web entry carrier: HTTP/1.1 + RFC6455 host + static assets + runtime glue (appendix v3 §3/§5/§9.1 B-case row 1).
//!
//! W0 skeleton (appendix v3 §12): the artifact registers its provide/inject
//! shape through the loader descriptor and answers the describe method. The
//! functional faces land with their own slices (W1-a..W5), each under its own
//! seven-step contract.

pub mod plugin_shell;
