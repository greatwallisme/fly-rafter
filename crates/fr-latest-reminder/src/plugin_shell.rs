// Rust guideline compliant 2026-12-30
//! The dylib plugin shell for the `latest-reminder` plugin (dsh
//! `latest-reminder/src/index.ts` 1:1).
//!
//! The plugin prepends one `agent/pre-step` listener that delegates first
//! and appends one sourced `user/message` reminder when the settled
//! decision enters the step with a message whose source kind is `user`.
//! The fr twin keeps that ordering through the ABI's deferred
//! continuation: `on_event` records the payload and answers
//! `STATUS_DEFERRED`, the host runs the rest of the chain, and `on_next`
//! receives the settled decision to append the reminder to.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use dougong_abi::{
    HostExports, STATUS_CAPACITY, STATUS_DEFERRED, STATUS_FAILED, STATUS_OK, write_out,
};
use jiff::tz::TimeZone;
use serde_json::{Value, json};

use crate::domain::{
    REMINDER_LANGUAGES, SECTION_NAME, SOURCE_KIND, process_zone, reminder_language,
    render_reminder, resolve_zone,
};

/// The dylib artifact name (the descriptor's `name`).
pub const PLUGIN_NAME: &str = "fr-latest-reminder";

/// The one kernel-event id the descriptor's listen map binds.
pub const EV_PRE_STEP: u32 = 1;

/// The descriptor the loader consumes: no provided service, no injected
/// faces, and the one listened pre-step event.
fn descriptor_json() -> String {
    json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": [],
        "inject": [],
        "listen": {"agent/pre-step": 1},
    })
    .to_string()
}

/// The resolved row configuration.
#[derive(Debug, Clone)]
pub struct RowConfig {
    /// The reminder language.
    language: String,
    /// The fallback zone when the person's message reports none.
    fallback_zone: TimeZone,
}

/// The deferred pre-step payload: the session the chain belongs to.
#[derive(Debug, Clone)]
struct PendingStep {
    session_id: String,
}

/// The per-activation shell state.
#[derive(Debug)]
pub struct ShellState {
    config: RowConfig,
    pending: Mutex<Option<PendingStep>>,
    /// The clock read: `None` uses the process wall clock, `Some` pins a
    /// value for the deterministic unit-test arm.
    now: Option<i64>,
}

/// The process locale used when the row names no language (the dsh
/// `Intl.DateTimeFormat().resolvedOptions().locale` arm: the POSIX locale
/// variables, English when absent).
fn process_locale() -> String {
    for name in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(value) = fr_config::process::var(name)
            && !value.trim().is_empty()
        {
            return value;
        }
    }
    "en".to_owned()
}

/// Resolves one row config (dsh `Config`: `language` union and
/// `timeZone` string; invalid values fail the load).
///
/// # Errors
///
/// The dsh refusal texts.
pub fn resolve_config(config: &Value) -> Result<RowConfig, String> {
    let language = match config.get("language") {
        None | Some(Value::Null) => reminder_language(&process_locale()).to_owned(),
        Some(Value::String(word)) if REMINDER_LANGUAGES.contains(&word.as_str()) => word.clone(),
        Some(Value::String(other)) => {
            return Err(format!(
                "latest-reminder: language must be one of {}, got {other:?}",
                REMINDER_LANGUAGES.join(", ")
            ));
        }
        Some(_) => return Err("latest-reminder: language must be a string".to_owned()),
    };
    let fallback_zone = match config.get("time-zone") {
        None | Some(Value::Null) => process_zone()
            .map_err(|error| format!("latest-reminder: invalid IANA timeZone: {error}"))?,
        Some(Value::String(name)) => resolve_zone(name)
            .map_err(|_error| format!("latest-reminder: invalid IANA timeZone {}", json!(name)))?,
        Some(_) => return Err("latest-reminder: time-zone must be a string".to_owned()),
    };
    // Validate the zone at load (dsh renders one line at load to validate
    // the zone).
    render_reminder(0, &fallback_zone, &language)
        .map_err(|error| format!("latest-reminder: invalid IANA timeZone: {error}"))?;
    Ok(RowConfig {
        language,
        fallback_zone,
    })
}

impl ShellState {
    /// Builds the shell over one resolved config.
    #[must_use]
    pub const fn new(config: RowConfig) -> Self {
        Self {
            config,
            pending: Mutex::new(None),
            now: None,
        }
    }

    /// The shell with a pinned clock (the deterministic unit-test arm).
    #[must_use]
    pub const fn with_clock(config: RowConfig, now: i64) -> Self {
        Self {
            config,
            pending: Mutex::new(None),
            now: Some(now),
        }
    }

    fn now_ms(&self) -> i64 {
        self.now.unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| {
                    i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
                })
        })
    }

    /// Records the pre-step payload (the prepended listener's delegation
    /// half).
    fn handle_pre_step(&self, payload: &[u8]) -> Result<(), String> {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct PreStepMirror {
            session_id: String,
        }
        let event: PreStepMirror = serde_json::from_slice(payload)
            .map_err(|error| format!("agent/pre-step payload is invalid: {error}"))?;
        let mut slot = self
            .pending
            .lock()
            .map_err(|_poisoned| "latest-reminder pending slot lock poisoned".to_owned())?;
        let replaced = slot.replace(PendingStep {
            session_id: event.session_id.clone(),
        });
        drop(slot);
        if let Some(stale) = replaced
            && stale.session_id != event.session_id
        {
            eprintln!(
                "fr: latest-reminder: dropped an unsettled reminder for session \"{}\"",
                stale.session_id
            );
        }
        Ok(())
    }

    /// Settles the deferred pre-step: appends one reminder behind the last
    /// user message of the settled entering decision.
    fn settle_pre_step(&self, chain: &[u8], chain_failed: bool) -> Vec<u8> {
        let pending = self.pending.lock().ok().and_then(|mut slot| slot.take());
        if chain_failed {
            return chain.to_vec();
        }
        let Some(pending) = pending else {
            return chain.to_vec();
        };
        let Ok(mut value) = serde_json::from_slice::<Value>(chain) else {
            return chain.to_vec();
        };
        if let Some(chain_session) = value.get("sessionId").and_then(Value::as_str)
            && chain_session != pending.session_id
        {
            eprintln!(
                "fr: latest-reminder: dropped a reminder for session \"{}\" at the settlement of \"{chain_session}\"",
                pending.session_id
            );
            return chain.to_vec();
        }
        let Some(Value::Array(mut messages)) = value.get_mut("messages").map(Value::take) else {
            return chain.to_vec();
        };
        match value.get("kind").and_then(Value::as_str) {
            Some("enter") => {}
            Some(_) => return chain.to_vec(),
            None => {
                value = json!({ "kind": "enter" });
            }
        }
        let Some(last_user) = messages.iter().rev().find(|message| {
            message.pointer("/source/kind").and_then(Value::as_str) == Some("user")
        }) else {
            // A step without a person's message receives no line.
            return chain.to_vec();
        };
        let reported_zone = last_user
            .pointer("/source/clientTimeZone")
            .and_then(Value::as_str);
        let zone = reported_zone
            .and_then(|name| resolve_zone(name).ok())
            .unwrap_or_else(|| self.config.fallback_zone.clone());
        let Ok(text) = render_reminder(self.now_ms(), &zone, &self.config.language) else {
            return chain.to_vec();
        };
        let reminder = json!({
            "role": "user",
            "id": mint_message_id(),
            "content": [{ "type": "text", "text": format!("<system-reminder>\n{text}\n</system-reminder>") }],
            "source": {
                "kind": SOURCE_KIND,
                "form": "snapshot",
                "sections": [{ "name": SECTION_NAME, "text": text }],
            },
        });
        messages.push(reminder);
        if let Some(map) = value.as_object_mut() {
            map.insert("messages".to_owned(), Value::Array(messages));
        }
        serde_json::to_vec(&value).unwrap_or_else(|_| chain.to_vec())
    }
}

/// Mints one durable message id (the wire `id` field every message carries).
fn mint_message_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let serial = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0_u64, |elapsed| elapsed.subsec_nanos().into());
    format!("latest-reminder-{nanos:x}-{serial:x}")
}

/// Writes one activation refusal where an operator can read it.
fn report_setup_failure(message: &str) {
    use std::io::Write as _;
    let _ = writeln!(std::io::stderr(), "fr: {PLUGIN_NAME}: {message}");
}

pub(crate) unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: host buffer contract.
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(crate) unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    let text = descriptor_json();
    // SAFETY: host buffer contract.
    if unsafe { write_out(text.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(crate) unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut c_void {
    let config_bytes: &[u8] = if config.is_null() || config_len == 0 {
        b"null"
    } else {
        // SAFETY: the activation contract keeps `config` readable for this
        // call; absent config arrives as null.
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let value: Value = match serde_json::from_slice(config_bytes) {
        Ok(value) => value,
        Err(error) => {
            report_setup_failure(&format!("config decode failed: {error}"));
            return std::ptr::null_mut();
        }
    };
    if let Err(error) = fr_schema::validate_plugin_config(PLUGIN_NAME, &value) {
        report_setup_failure(&error);
        return std::ptr::null_mut();
    }
    let config = match resolve_config(&value) {
        Ok(config) => config,
        Err(error) => {
            report_setup_failure(&error);
            return std::ptr::null_mut();
        }
    };
    let _ = host;
    Box::into_raw(Box::new(ShellState::new(config))).cast::<c_void>()
}

pub(crate) unsafe extern "C" fn call(
    _handle: *mut c_void,
    method: u32,
    _payload: *const u8,
    _payload_len: usize,
    out: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32 {
    let body = json!({ "error": { "name": "Error", "message": format!("unknown {PLUGIN_NAME} method {method}") } })
        .to_string();
    // SAFETY: host buffer contract.
    let _ = unsafe { write_out(body.as_bytes(), out, out_cap, out_len) };
    STATUS_FAILED
}

pub(crate) unsafe extern "C" fn on_event(
    handle: *mut c_void,
    event: u32,
    _mode: u32,
    in_data: *const u8,
    in_len: usize,
    next_available: u32,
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
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    if event != EV_PRE_STEP {
        let body = json!({ "error": format!("unknown latest-reminder event {event}") }).to_string();
        // SAFETY: host buffer contract.
        let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
        return STATUS_FAILED;
    }
    if next_available != 1 {
        if let Ok(mut slot) = state.pending.lock() {
            *slot = None;
        }
        return STATUS_FAILED;
    }
    match state.handle_pre_step(payload) {
        Ok(()) => STATUS_DEFERRED,
        Err(message) => {
            if let Ok(mut slot) = state.pending.lock() {
                *slot = None;
            }
            eprintln!("fr: latest-reminder: pre-step declined: {message}");
            let body = json!({ "error": message }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            STATUS_FAILED
        }
    }
}

pub(crate) unsafe extern "C" fn on_next(
    handle: *mut c_void,
    _event: u32,
    chain_status: i32,
    data: *const u8,
    len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: live handle per the export-table contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let chain: &[u8] = if len == 0 || data.is_null() {
        &[]
    } else {
        // SAFETY: `len` is nonzero and `data` non-null here, valid for
        // `len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(data, len) }
    };
    let reply = state.settle_pre_step(chain, chain_status != STATUS_OK);
    // SAFETY: host buffer contract.
    if unsafe { write_out(&reply, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(crate) unsafe extern "C" fn teardown(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly
    // once.
    drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
}

#[cfg(test)]
mod tests;
