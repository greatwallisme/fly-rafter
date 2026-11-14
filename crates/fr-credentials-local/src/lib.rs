//! The file-backed credentials provider plugin (dsh `credentials-local`
//! 1:1): the `.credentials.yaml` document face, the owner-only permission
//! gate, the watch hot-publish loop, and the locked read-modify-write
//! path over the `credentials` service seam.

pub mod document;
pub mod plugin_shell;
