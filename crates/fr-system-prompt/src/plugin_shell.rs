// Rust guideline compliant 2026-10-28
//! The C-ABI dylib plugin shell (PRD 4.5): fr-system-prompt's artifact
//! surface over the dougong dynamic channel.
//!
//! Kernel-family edge: this module is the only `dougong-abi` consumer.
//! The shell provides the `system-prompt` service; `setup` stashes the
//! copied `HostExports` vtable so callback endpoints (Q86-A) resolve
//! through outbound `require`. The service is synchronous (the
//! fr-session append precedent: bounded local I/O on the service path),
//! so `teardown` only reclaims the state.

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};

use crate::instructions::config::InstructionConfig;
use crate::instructions::files::StdFs;
use crate::registry::RegistryConfig;
use crate::service::{PromptService, RequireSeam, ServiceError};

pub use crate::section_order::METHOD_GET_SECTION_ORDER;
pub use crate::service::{
    METHOD_ASSEMBLE, METHOD_COMPOSE_INSTRUCTIONS, METHOD_REFRESH_CONTEXT, METHOD_REGISTER_CONTEXT,
    METHOD_REGISTER_SECTION, METHOD_REGISTER_TOOLS, METHOD_REGISTER_VARIABLE,
    METHOD_RELEASE_BY_OWNER, METHOD_UNREGISTER, SERVICE_NAME,
};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-system-prompt";

/// The listened event id the descriptor's listen map binds.
///
/// The session lifecycle's terminal edge, which reclaims the per-session
/// compose state (the dsh reference keeps those rows in `WeakMap`s that
/// die with the session object).
pub const EV_DISPOSED: u32 = 1;

/// The descriptor the loader consumes: the `system-prompt` service over
/// the dynamic channel, no injected dependencies, one listener on the
/// session lifecycle's terminal edge. The
/// registered sections' textProvider endpoints ride runtime grants (the
/// D31 lane the providers' own setups take — the approval section's
/// identical judgment), not inject declarations: declaring them here
/// closes a declaration cycle (`system-prompt -> builtin-tools ->
/// approval -> system-prompt`) the kernel can never order.
/// The
/// version is sourced from crate metadata so it cannot drift.
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-system-prompt\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"system-prompt\"],\"inject\":[],\"listen\":",
    "{\"session/disposed\":1}}"
)
.as_bytes();

/// The shell state: the service plus its copied require vtable.
pub struct ShellState {
    service: PromptService,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState")
            .field("service", &self.service)
            .finish()
    }
}

/// One activation row's config (dsh `static Config`): the presentation
/// switches plus the workspace-instruction loader bounds.
///
/// Absent keys keep the deployment defaults (identity and runtime
/// context on, 64 KiB instruction budget), so an unpatched row behaves
/// exactly as before the channel existed. A row that names a key
/// outranks the defaults (PRD 6.1/6.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowConfig {
    registry: RegistryConfig,
    instructions: InstructionConfig,
}

impl Default for RowConfig {
    fn default() -> Self {
        Self {
            registry: RegistryConfig::default(),
            instructions: InstructionConfig::base_patch(),
        }
    }
}

impl RowConfig {
    /// Parses the ABI v7 config bytes; absent, empty, or JSON `null`
    /// yields the deployment defaults. The wire keys are kebab-case
    /// (schema spelling), the domain structs camelCase, so the mapping
    /// is explicit. Unknown keys are ignored (the assembly rail owns
    /// the closed-object gate).
    fn parse(bytes: &[u8]) -> Result<Self, String> {
        let value: serde_json::Value = if bytes.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::from_slice(bytes)
                .map_err(|error| format!("fr-system-prompt config: {error}"))?
        };
        if value.is_null() {
            return Ok(Self::default());
        }
        let boolean = |key: &str| -> Result<Option<bool>, String> {
            match value.get(key) {
                None | Some(serde_json::Value::Null) => Ok(None),
                Some(serde_json::Value::Bool(flag)) => Ok(Some(*flag)),
                Some(_) => Err(format!("fr-system-prompt config: {key} must be a boolean")),
            }
        };
        let string = |key: &str| -> Result<Option<String>, String> {
            match value.get(key) {
                None | Some(serde_json::Value::Null) => Ok(None),
                Some(serde_json::Value::String(text)) => Ok(Some(text.clone())),
                Some(_) => Err(format!("fr-system-prompt config: {key} must be a string")),
            }
        };
        let strings = |key: &str| -> Result<Option<Vec<String>>, String> {
            match value.get(key) {
                None | Some(serde_json::Value::Null) => Ok(None),
                Some(serde_json::Value::Array(items)) => items
                    .iter()
                    .map(|item| {
                        item.as_str().map(str::to_owned).ok_or_else(|| {
                            format!("fr-system-prompt config: {key} must be an array of strings")
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()
                    .map(Some),
                Some(_) => Err(format!(
                    "fr-system-prompt config: {key} must be an array of strings"
                )),
            }
        };
        let number = |key: &str| -> Result<Option<f64>, String> {
            match value.get(key) {
                None | Some(serde_json::Value::Null) => Ok(None),
                Some(serde_json::Value::Number(number)) => {
                    number.as_f64().map(Some).ok_or_else(|| {
                        format!("fr-system-prompt config: {key} must be a finite number")
                    })
                }
                Some(_) => Err(format!("fr-system-prompt config: {key} must be a number")),
            }
        };
        let defaults = InstructionConfig::base_patch();
        let registry = RegistryConfig {
            include_harness_identity: boolean("include-harness-identity")?,
            include_runtime_context: boolean("include-runtime-context")?,
            persona_prefix: string("persona-prefix")?,
            persona_suffix: string("persona-suffix")?,
            tool_order: strings("tool-order")?,
        };
        // The rail types both budgets as numbers, the domain as integers.
        // Truncation toward zero mirrors the dsh JS expression on a
        // fractional byte cap; both budgets stay far below 2^53.
        #[expect(
            clippy::cast_possible_truncation,
            reason = "the rail bounds the budget far below 2^53; a fractional cap truncates toward zero exactly as the dsh JS expression does"
        )]
        let max_bytes = match number("max-bytes")? {
            None => defaults.max_bytes,
            Some(value) if value.is_finite() => value as i64,
            Some(_) => {
                return Err("fr-system-prompt config: max-bytes must be a finite number".to_owned());
            }
        };
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the guard rejects negatives and non-finite values; the byte cap stays far below 2^53"
        )]
        let max_source_bytes = match number("max-source-bytes")? {
            None => None,
            Some(value) if value.is_finite() && value >= 0.0 => Some(value as u64),
            Some(_) => {
                return Err(
                    "fr-system-prompt config: max-source-bytes must be a non-negative number"
                        .to_owned(),
                );
            }
        };
        let instructions = InstructionConfig {
            project_root_markers: strings("project-root-markers")?,
            max_bytes,
            max_source_bytes,
            ..defaults
        };
        Ok(Self {
            registry,
            instructions,
        })
    }
}

impl ShellState {
    /// Assembles the state over one copied vtable (a null host keeps the
    /// unattached resolver: endpoint providers then fail assembly).
    ///
    /// Returns `None` when the registry configuration fails (an
    /// ambiguous tool order, so a build inconsistency or a refused row);
    /// `setup` then declines activation with a null handle (the
    /// fr-session judgment).
    #[must_use]
    pub fn try_new(host: Option<RequireSeam>, config: &RowConfig) -> Option<Self> {
        let mut service =
            PromptService::new(&config.registry, &config.instructions, Box::new(StdFs)).ok()?;
        if let Some(seam) = host {
            service.attach_require_seam(seam);
        }
        Some(Self { service })
    }

    /// The hosted service (tests drive registrations and compose).
    #[must_use]
    pub const fn service(&self) -> &PromptService {
        &self.service
    }
}

/// One failed method call (the `{"error": ...}` `STATUS_FAILED` body).
#[derive(Debug)]
pub enum ShellFailure {
    /// The service failure text.
    Text(String),
}

/// Serves one method invocation against the shell state.
///
/// # Errors
///
/// Returns the failure the host surfaces as `STATUS_FAILED`.
pub fn dispatch(
    state: &mut ShellState,
    method: u32,
    payload: &[u8],
) -> Result<Vec<u8>, ShellFailure> {
    match crate::service::serve(&mut state.service, method, payload) {
        Ok(reply) => Ok(reply),
        Err(ServiceError(text)) => Err(ShellFailure::Text(text)),
    }
}

unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host guarantees a `cap`-sized out-buffer and a writable
    // `len` slot (export-table contract).
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(DESCRIPTOR, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

// ABI v3 hands the outbound `HostExports` vtable here; the service copies
// it so callback endpoints resolve through outbound `require`.
unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::os::raw::c_void {
    let config_bytes: &[u8] = if config.is_null() {
        b"null"
    } else {
        // SAFETY: the activation contract keeps `config` readable
        // for this call; absent config arrives as null.
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let config_value: serde_json::Value = match serde_json::from_slice(config_bytes) {
        Ok(value) => value,
        Err(_) => return std::ptr::null_mut(),
    };
    if fr_schema::validate_plugin_config("fr-system-prompt", &config_value).is_err() {
        return std::ptr::null_mut();
    }
    let Ok(row) = RowConfig::parse(config_bytes) else {
        // A row the rail accepts but the reader cannot honour declines
        // the activation fail-closed.
        return std::ptr::null_mut();
    };
    let seam = if host.is_null() {
        None
    } else {
        // SAFETY: the vtable contract guarantees validity for this call;
        // copying by value is the sanctioned pattern (dylib-plugin.md).
        Some(RequireSeam::new(unsafe { *host }))
    };
    let Some(state) = ShellState::try_new(seam, &row) else {
        // Decline activation (null handle); the default configuration
        // failing is a build inconsistency, never a runtime input.
        return std::ptr::null_mut();
    };
    Box::into_raw(Box::new(state)).cast::<std::ffi::c_void>()
}

unsafe extern "C" fn call(
    handle: *mut std::os::raw::c_void,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // The host contract delivers `in_data` valid for `in_len` readable
    // bytes; an empty payload arrives as null/0 and never dereferences
    // the pointer, which `from_raw_parts` requires non-null even for a
    // zero-length slice.
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid
        // for `in_len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until the
    // matching `teardown`, which the host never overlaps with a call; the
    // host serializes calls per the export-table contract, so the mutable
    // borrow is exclusive.
    let state = unsafe { &mut *(handle.cast::<ShellState>()) };
    let reply = match dispatch(state, method, payload) {
        Ok(reply) => reply,
        Err(ShellFailure::Text(message)) => {
            let body = serde_json::json!({ "error": message }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            return STATUS_FAILED;
        }
    };
    // SAFETY: host buffer contract.
    if unsafe { write_out(&reply, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn on_event(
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
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid
        // for `in_len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until the
    // matching `teardown`; the host serializes events against calls.
    let state = unsafe { &mut *(handle.cast::<ShellState>()) };
    let outcome = match event {
        EV_DISPOSED => handle_session_disposed(state, payload),
        other => Err(format!("unknown system-prompt event {other}")),
    };
    let (status, body) = match outcome {
        Ok(()) => (STATUS_OK, b"{}".to_vec()),
        Err(message) => (
            STATUS_FAILED,
            serde_json::json!({ "error": message })
                .to_string()
                .into_bytes(),
        ),
    };
    // SAFETY: host buffer contract.
    if unsafe { write_out(&body, out, cap, out_len) } {
        status
    } else {
        STATUS_CAPACITY
    }
}

/// Handles one `session/disposed` crossing: the session's compose state
/// leaves with it (the dsh `WeakMap` reclamation, `instructionVersions`
/// and `baselinePreparations` both).
fn handle_session_disposed(state: &mut ShellState, payload: &[u8]) -> Result<(), String> {
    let session = serde_json::from_slice::<serde_json::Value>(payload)
        .map_err(|error| format!("session/disposed payload is invalid: {error}"))?
        .get("sessionId")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "session/disposed payload requires sessionId".to_owned())?
        .to_owned();
    state.service.forget_session(&session);
    Ok(())
}

const unsafe extern "C" fn on_next(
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

unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // The service owns no threads; reclaim the state.
    // SAFETY: the handle was produced by `setup` and torn down exactly
    // once.
    drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
}

/// Export table for the fr-system-prompt dylib artifact; the host
/// resolves this symbol by name at load time.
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

#[cfg(test)]
mod tests {
    use super::{
        METHOD_ASSEMBLE, METHOD_REGISTER_SECTION, PLUGIN_NAME, RowConfig, ShellState, dispatch,
    };
    use crate::service::METHOD_DESCRIBE;

    #[test]
    fn describe_reports_the_shell_metadata() {
        let mut state =
            ShellState::try_new(None, &RowConfig::default()).expect("default configuration");
        let reply = dispatch(&mut state, METHOD_DESCRIBE, b"{}").expect("describe");
        let parsed: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(parsed["name"], "fr-system-prompt");
        assert_eq!(parsed["service"], "system-prompt");
        assert_eq!(parsed["abiVersion"], dougong_abi::ABI_VERSION);
    }

    #[test]
    fn descriptor_declares_the_system_prompt_service() {
        let parsed: serde_json::Value = serde_json::from_slice(super::DESCRIPTOR).expect("json");
        assert_eq!(parsed["name"], PLUGIN_NAME);
        assert_eq!(parsed["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(parsed["provide"][0], "system-prompt");
        assert_eq!(parsed["inject"], serde_json::json!([]));
        assert_eq!(
            parsed["listen"],
            serde_json::json!({ "session/disposed": 1 })
        );
    }

    /// The session's terminal edge reclaims the per-session compose state:
    /// the dsh reference keeps `instructionVersions` /
    /// `baselinePreparations` in `WeakMap`s, so nothing there can outlive
    /// the session object; the fr table must be told.
    #[test]
    fn session_disposed_reclaims_the_compose_state() {
        let mut state =
            ShellState::try_new(None, &RowConfig::default()).expect("default configuration");
        let compose = br#"{"sessionId":"s1","cwd":"/tmp"}"#;
        dispatch(&mut state, super::METHOD_COMPOSE_INSTRUCTIONS, compose)
            .expect("compose creates the session row");
        assert_eq!(state.service.tracked_session_count(), 1);

        let disposed = br#"{"sessionId":"s1"}"#;
        let mut reply = [0u8; 16];
        let mut written = 0usize;
        // SAFETY: the state was built by `try_new` in this test and is
        // live for the call; the payload, reply buffer, and length slot
        // are local stack values valid for their stated lengths.
        let outcome = unsafe {
            super::on_event(
                (&raw mut state).cast::<std::os::raw::c_void>(),
                super::EV_DISPOSED,
                0,
                disposed.as_ptr(),
                disposed.len(),
                0,
                reply.as_mut_ptr(),
                reply.len(),
                &raw mut written,
            )
        };
        assert_eq!(outcome, dougong_abi::STATUS_OK);
        assert_eq!(&reply[..written], b"{}");
        assert_eq!(
            state.service.tracked_session_count(),
            0,
            "the disposed session leaves no compose row"
        );
    }

    #[test]
    fn shell_assembles_and_fails_through_the_error_shape() {
        let mut state =
            ShellState::try_new(None, &RowConfig::default()).expect("default configuration");
        let reply = dispatch(&mut state, METHOD_ASSEMBLE, b"{}").expect("assemble");
        let parsed: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        assert!(
            parsed["sections"]
                .as_array()
                .is_some_and(|sections| !sections.is_empty())
        );
        let section = br#"{"name":"x","order":1,"text":"t"}"#;
        dispatch(&mut state, METHOD_REGISTER_SECTION, section).expect("register");
        // Repeated names are allowed (dsh 0.4): the latest live registration
        // wins, and an empty retirement is refused through the error shape.
        dispatch(&mut state, METHOD_REGISTER_SECTION, section).expect("repeat");
        let invalid = br#"{"name":"y","order":1,"text":"t","retirement":"  "}"#;
        let failure =
            dispatch(&mut state, METHOD_REGISTER_SECTION, invalid).expect_err("empty retirement");
        assert!(
            matches!(failure, super::ShellFailure::Text(ref text) if text.contains("requires nonempty literal text")),
            "{failure:?}"
        );
    }

    /// The activation row outranks the deployment defaults. The
    /// regression this pins: the shell validated the row and then built
    /// every config from defaults, so `include-harness-identity: false`
    /// left the identity sentence in the assembled prompt.
    #[test]
    fn the_row_config_reaches_the_registry() {
        let row = RowConfig::parse(br#"{"include-harness-identity":false}"#).expect("row config");
        assert_eq!(row.registry.include_harness_identity, Some(false));
        let mut state = ShellState::try_new(None, &row).expect("assembled configuration");
        let reply = dispatch(&mut state, METHOD_ASSEMBLE, b"{}").expect("assemble");
        let parsed: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        let sections = parsed["sections"].as_array().expect("sections");
        assert!(
            sections
                .iter()
                .all(|section| section.get("name").and_then(|name| name.as_str())
                    != Some("harness:identity")),
            "the identity section is suppressed: {sections:?}"
        );
    }

    /// An absent key keeps the deployment default; a malformed value or
    /// a refused tool order declines the activation.
    #[test]
    fn an_absent_row_key_keeps_the_deployment_defaults() {
        let row = RowConfig::parse(b"{}").expect("empty row");
        let defaults = RowConfig::default();
        assert_eq!(row, defaults);
        assert!(
            RowConfig::parse(br#"{"include-harness-identity":"no"}"#).is_err(),
            "a non-boolean switch refuses"
        );
        assert!(
            RowConfig::parse(br#"{"max-bytes":"big"}"#).is_err(),
            "a non-number budget refuses"
        );
        // The domain refuses an order carrying the rest marker twice.
        let refused =
            RowConfig::parse(br#"{"tool-order":["<unlisted-tools>","<unlisted-tools>"]}"#)
                .expect("the row parses");
        assert!(
            ShellState::try_new(None, &refused).is_none(),
            "the registry refuses an ambiguous tool order at construction"
        );
    }

    #[test]
    fn unknown_methods_fail_with_text() {
        let mut state =
            ShellState::try_new(None, &RowConfig::default()).expect("default configuration");
        let failure = dispatch(&mut state, 42, b"{}").expect_err("unknown");
        assert!(
            matches!(failure, super::ShellFailure::Text(ref text) if text.contains("unknown fr-system-prompt method 42")),
            "{failure:?}"
        );
    }
}
