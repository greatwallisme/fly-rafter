// Rust guideline compliant 2026-12-19
//! The C-ABI export table for the `fr-subprocess-ssh` dylib plugin.

use dougong_abi::PluginExports;

#[unsafe(no_mangle)]
pub static DOUGONG_PLUGIN_EXPORTS: PluginExports = PluginExports {
    abi_version: dougong_abi::ABI_VERSION,
    name: crate::plugin_shell::name,
    descriptor: crate::plugin_shell::descriptor,
    setup: crate::plugin_shell::setup,
    call: crate::plugin_shell::call,
    on_event: crate::plugin_shell::on_event,
    on_next: crate::plugin_shell::on_next,
    teardown: crate::plugin_shell::teardown,
};
