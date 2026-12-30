// Rust guideline compliant 2026-12-30
//! The dylib export table, isolated in its own module (the 18b CGU
//! co-location finding: the version script promotes the symbol to an
//! exported GC root in every cdylib link).

use dougong_abi::{ABI_VERSION, PluginExports};

use crate::plugin_shell::{call, descriptor, on_event, on_next, plugin_name, setup, teardown};

/// Export table for the fr-deliverable-file-references dylib artifact.
#[unsafe(no_mangle)]
pub static DOUGONG_PLUGIN_EXPORTS: PluginExports = PluginExports {
    abi_version: ABI_VERSION,
    name: plugin_name,
    descriptor,
    on_event,
    on_next,
    setup,
    call,
    teardown,
};
