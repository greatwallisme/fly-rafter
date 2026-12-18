// Rust guideline compliant 2026-12-18
//! The dylib export table, isolated in its own module (the 18b CGU
//! co-location finding).

use dougong_abi::{ABI_VERSION, PluginExports};

use crate::plugin_shell::{call, descriptor, on_event, on_next, plugin_name, setup, teardown};

/// Export table for the fr-webhook-github dylib artifact.
#[unsafe(no_mangle)]
pub static DOUGONG_PLUGIN_EXPORTS: PluginExports = PluginExports {
    abi_version: ABI_VERSION,
    name: plugin_name,
    descriptor,
    setup,
    call,
    on_event,
    on_next,
    teardown,
};
