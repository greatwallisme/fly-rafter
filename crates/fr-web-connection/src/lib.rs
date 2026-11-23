// Rust guideline compliant 2026-11-23
//! M5 Web connection: trust fence / launch-token auth / peer lifecycle / /api bridge (appendix v3 §4/§9.1 B-case row 2).
//!
//! W0 skeleton (appendix v3 §12): the artifact registers its provide/inject
//! shape through the loader descriptor and answers the describe method. The
//! functional faces land with their own slices (W1-a..W5), each under its own
//! seven-step contract.

pub mod plugin_shell;
