//! The fr-sdk-answerer witness names and static descriptor.

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-sdk-answerer";

/// The provided answerer endpoint service.
pub const PROVIDED_SERVICE: &str = fr_wire::sdk::ANSWERER_SERVICE;

/// The descriptor the loader consumes: provides `sdk-answerer`, injects
/// the startup handshake, the tool abort-state probe, and the two
/// answerer-chain providers it registers with, and listens to no events.
pub const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-sdk-answerer\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"sdk-answerer\"],\"inject\":[\"sdk-startup\",\"tools\",",
    "\"approval\",\"user-questions\"],\"listen\":{}}"
)
.as_bytes();
