// Rust guideline compliant 2026-11-10
//! The mount manager's wire vocabulary: the plugin identity, the two
//! routing listen ids, and the shared `mcp` service face.

/// The endpoint kind labels the routing frame carries (the vocabulary the
/// per-server connection shell classifies against as well).
pub use fr_wire::services::McpRouteKind;
pub use fr_wire::services::mcp::{METHOD_DESCRIBE, METHOD_MOUNT, METHOD_UNMOUNT, SERVICE_NAME};

/// The plugin name the loader diagnostics carry.
pub const PLUGIN_NAME: &str = "fr-mcp-mount";
/// The tool-routing event listen id (descriptor `listen` map).
pub const LISTEN_ID_TOOLS_ROUTE: u32 = 1;
/// The resource-routing event listen id.
pub const LISTEN_ID_RESOURCES_REQUEST: u32 = 2;
