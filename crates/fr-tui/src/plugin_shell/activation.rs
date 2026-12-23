use super::{
    HostLink, ShellState, call, coalesce_bus, decode_event, resolve_alternate_screen,
    resolve_autocomplete_max_visible, resolve_editor_padding_x, resolve_exit_output,
    resolve_output_pad, resolve_show_hardware_cursor, resolve_show_reasoning,
    resolve_terminal_scrollback, resolve_theme,
};
use dougong_abi::ABI_VERSION;
use dougong_abi::HostExports;
use dougong_abi::PluginExports;
use dougong_abi::STATUS_CAPACITY;
use dougong_abi::STATUS_FAILED;
use dougong_abi::STATUS_OK;
use dougong_abi::write_out;
use serde_json::Value;
use serde_json::json;
use std::io::Write as _;
use std::sync::atomic::Ordering;

/// The provided startup service name.
pub const PROVIDED_STARTUP: &str = "tui-startup";

/// The provided interaction service name.
pub const PROVIDED_INTERACTION: &str = "tui-interaction";

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-tui";

/// Startup method: shell metadata echo.
pub const STARTUP_METHOD_DESCRIBE: u32 = 0;

/// Startup method: adopt the boot-window facts.
pub const STARTUP_METHOD_ADOPT_FACTS: u32 = 2;

/// Startup method: read the facts back.
pub const STARTUP_METHOD_FACTS: u32 = 3;

/// Interaction method: shell metadata echo (disjoint from the startup 0).
pub const INTERACTION_METHOD_DESCRIBE: u32 = 10;

/// Interaction method: one approval ask.
pub const INTERACTION_METHOD_APPROVAL: u32 = 11;

/// Interaction method: one question ask.
pub const INTERACTION_METHOD_QUESTION: u32 = 12;

pub(super) const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-tui\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"tui-startup\",\"tui-interaction\",\"tui-view\"],\"inject\":[\"agent\",\
     \"session-persistence\",\"session-query\",\"session-projections\",\"subagents\",\
     \"approval\",\"user-questions\",\"permission-presets\",\"commands\",\"attachments\",\
     \"session-title\",\"llm\",\"skills\",\"agent-default-model\",\"agentPresets\",\
     \"schedule\",\"workspace\",\"session-projection-cache\",\"token-meter\",\"jobs\",\"fs\",\
     \"settings\",\"pluginInventory\",\"mcp-resources\",\"credentials\",\"terminals\",\
     \"workspaceChanges\",\"ide\"],\
     \"listen\":{\"agent/status\":1,\"agent/error\":2,\"agent/assistant-stream\":3,\
     \"session/event\":4,\"session/created\":5,\"commands/change\":6,\
     \"command/executed\":7,\
     \"subagent/start\":9,\"subagent/end\":10,\"schedule/changed\":11,\
     \"goal/activation-changed\":12,\"ide/selection-changed\":19}}"
)
.as_bytes();

/// Writes one line to stderr without the `print` macro lint family.
pub fn writeln_stderr(message: &str) -> std::io::Result<()> {
    let mut stderr = std::io::stderr().lock();
    writeln!(stderr, "{message}")
}

/// Writes one line to the preserved terminal console handle.
pub(super) fn writeln_console(console: &mut std::fs::File, message: &str) {
    let _ = writeln!(console, "{message}");
    let _ = console.flush();
}

pub(super) unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host guarantees a `cap`-sized out-buffer and a writable
    // `len` slot (export-table contract).
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(super) unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(DESCRIPTOR, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(super) unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::os::raw::c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: the host exports pointer is valid for the duration of
    // `setup`; the vtable is copied by value (v3 contract).
    let host = unsafe { *host };
    let link = HostLink::new(host);
    let state = Box::new(ShellState::new(link));
    // The activation document carries the boot facts (`app`/`model`/
    // `entryConfig`) with the DECLARED tui row preserved under
    // `entryConfig` — the host overwrites the row config wholesale, so
    // the reasoning gate must read the entryConfig section (the same
    // shape fr-acp/fr-sdk consume; foundation.md item 13, spec
    // task-req-fr-tui-tui.md "初值 = TUI 行 config 键 show-reasoning").
    // A bare config document (a direct patch row or unit test) has no
    // `app` key and is used as-is. Anything absent or malformed keeps
    // the `true` default (the dsh `resolveTuiConfig ?? true` twin).
    if !config.is_null() && config_len > 0 {
        // SAFETY: the loader-owned config buffer is valid for `setup`.
        let bytes = unsafe { fr_host_link::read_host_slice(config, config_len) };
        if let Ok(value) = serde_json::from_slice::<Value>(bytes) {
            let section = if value.get("app").is_some() {
                value
                    .get("entryConfig")
                    .filter(|section| !section.is_null())
            } else {
                Some(&value)
            };
            if let Ok(mut slot) = state.show_reasoning.lock() {
                *slot = resolve_show_reasoning(section);
            }
            if let Ok(mut slot) = state.theme.lock() {
                *slot = resolve_theme(section);
            }
            if let Ok(mut slot) = state.alternate_screen.lock() {
                *slot = resolve_alternate_screen(section);
            }
            if let Ok(mut slot) = state.exit_output.lock() {
                *slot = resolve_exit_output(section);
            }
            if let Ok(mut slot) = state.editor_padding_x.lock() {
                *slot = resolve_editor_padding_x(section);
            }
            if let Ok(mut slot) = state.output_pad.lock() {
                *slot = resolve_output_pad(section);
            }
            if let Ok(mut slot) = state.show_hardware_cursor.lock() {
                *slot = resolve_show_hardware_cursor(section);
            }
            if let Ok(mut slot) = state.autocomplete_max_visible.lock() {
                *slot = resolve_autocomplete_max_visible(section);
            }
            if let Ok(mut slot) = state.terminal_scrollback.lock() {
                *slot = resolve_terminal_scrollback(section);
            }
            let (bindings, diagnostics) = crate::keymap::parse_config_with_diagnostics(section);
            if let Ok(mut slot) = state.keybindings.lock() {
                *slot = bindings;
            }
            for diagnostic in diagnostics {
                let _ = writeln_stderr(&format!("fr: tui: keybinding: {diagnostic}"));
            }
        }
    }
    // The answerer endpoints need the granted capability: grant it to the
    // two providers before registering (the D31 pattern).
    for target in [
        fr_wire::services::approval::SERVICE_NAME,
        fr_wire::services::user_questions::SERVICE_NAME,
    ] {
        if link.grant(target, PROVIDED_INTERACTION).is_err() {
            return std::ptr::null_mut();
        }
    }
    let mut tokens = Vec::new();
    for (service, method) in [
        (
            fr_wire::services::approval::SERVICE_NAME,
            INTERACTION_METHOD_APPROVAL,
        ),
        (
            fr_wire::services::user_questions::SERVICE_NAME,
            INTERACTION_METHOD_QUESTION,
        ),
    ] {
        let payload = json!({
            "endpoint": { "service": PROVIDED_INTERACTION, "method": method }
        });
        let Ok(bytes) = serde_json::to_vec(&payload) else {
            return std::ptr::null_mut();
        };
        let register = if service == fr_wire::services::approval::SERVICE_NAME {
            fr_wire::services::approval::METHOD_REGISTER_ANSWERER
        } else {
            fr_wire::services::user_questions::METHOD_REGISTER_ANSWERER
        };
        let Ok(reply) = link.require(service, register, &bytes) else {
            return std::ptr::null_mut();
        };
        let Ok(value) = serde_json::from_slice::<Value>(&reply) else {
            return std::ptr::null_mut();
        };
        let Some(token) = value.get("token").and_then(Value::as_u64) else {
            return std::ptr::null_mut();
        };
        tokens.push((service.to_owned(), token));
    }
    if let Ok(mut slot) = state.answerer_tokens.lock() {
        *slot = tokens;
    }
    Box::into_raw(state).cast::<std::os::raw::c_void>()
}

pub(super) unsafe extern "C" fn on_event(
    handle: *mut std::os::raw::c_void,
    event: u32,
    _mode: u32,
    in_data: *const u8,
    in_len: usize,
    _next_available: u32,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: live handle per the export-table contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null per the host
        // contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    if let Some(event) = decode_event(event, payload) {
        state.bus.push(event, coalesce_bus);
    }
    // SAFETY: host buffer contract; an empty JSON object reply.
    if unsafe { write_out(b"{}", out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(super) const unsafe extern "C" fn on_next(
    _handle: *mut std::os::raw::c_void,
    _event: u32,
    _chain_status: i32,
    _data: *const u8,
    _len: usize,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_FAILED
}

pub(super) unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    state.stop.store(true, Ordering::SeqCst);
    // Wake the select loop out of any bus wait so the join below converges.
    state.bus.close();
    // Close any generic view surface so its plugin releases session state.
    let shared = Some(std::sync::Arc::clone(&state.tui_view));
    let _ = crate::tui_view::close_active(&shared, &state.link, "teardown");
    // Unregister the answerer endpoints (best effort: a dead provider
    // cannot hold the teardown).
    if let Ok(tokens) = state.answerer_tokens.lock() {
        for (service, token) in tokens.iter() {
            let method = if service == fr_wire::services::approval::SERVICE_NAME {
                fr_wire::services::approval::METHOD_UNREGISTER_ANSWERER
            } else {
                fr_wire::services::user_questions::METHOD_UNREGISTER_ANSWERER
            };
            let payload = json!({ "token": token });
            if let Ok(bytes) = serde_json::to_vec(&payload) {
                let _ = state.link.require(service, method, &bytes);
            }
        }
    }
    if let Ok(mut ui) = state.ui.lock()
        && let Some(handle) = ui.take()
    {
        let _ = handle.join();
    }
}

/// Export table for the fr-tui dylib artifact.
#[cfg(feature = "plugin-export")]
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
