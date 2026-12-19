// Rust guideline compliant 2026-12-19
//! Private POSIX SSH helper runtime (dsh `packages/ssh/ssh-helper-runtime`
//! and `packages/ssh/ssh/src/helper.ts` behavioral port): the executable
//! process launched on the remote host serves the versioned request protocol
//! over stdin/stdout, owns file, process, terminal and confinement effects
//! using the installed local provider implementations, and authenticates
//! every forwarded stream with its per-stream capability.

pub mod fs_ops;
pub mod helper;
pub mod process_ops;
pub mod sandbox_ops;

pub use helper::{HelperEntry, run_helper};
