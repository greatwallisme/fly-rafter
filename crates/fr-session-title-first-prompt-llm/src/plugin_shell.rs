//! The dylib plugin shell of the first-prompt title provider.
//!
//! Descriptor, activation-time registration with the session-title
//! service, the LLM and log seams over the outbound vtable, and the
//! generate/cancel serve arms. The provider owns its reasoning selection
//! and output interpretation; the execution policy rides the shared
//! library.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use fr_session_title_llm::TitleLlmStream;
use fr_wire::services::llm;
use fr_wire::services::session_persistence;
use fr_wire::services::session_title;

use crate::provider::{
    ProviderConfig, frame_messages, resolve_provider_config, select_reasoning_effort,
    system_prompt_for, title_from_response,
};

/// The dsh provider id verbatim (the registration identity recorded with
/// the title).
pub const PROVIDER_ID: &str = "session-title-first-prompt-llm";

/// The provided service name the title service's registration endpoint
/// requires (the answerer endpoint-reference precedent; kebab per the
/// fr-wire judgment).
const PROVIDER_SERVICE: &str = "fr-session-title-provider";

/// Generate selector on the provider artifact's own export table.
const METHOD_GENERATE: u32 = 1;
/// Cancel selector (the dsh signal-composition carrier: supersession
/// flips the work flag and the drain loop aborts the generation).
const METHOD_CANCEL: u32 = 2;

/// Upper bound for one outbound round trip on the growable buffer
/// protocol (the dougong host documents a 16 MiB ceiling).
const MAX_REPLY_CAPACITY: usize = 16 * 1024 * 1024;

/// The descriptor the loader consumes: provides the provider service,
/// injects the title seam plus the LLM and session faces (the dsh inject
/// `[sessionTitle, llm, sessions]` verbatim mapping).
const DESCRIPTOR: &str = concat!(
    "{\"name\":\"fr-session-title-first-prompt-llm\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"fr-session-title-provider\"],\"inject\":[\"session-title\",",
    "\"llm\",\"session-persistence\"]}"
);

/// One copied host vtable with the outbound arms this shell uses (the
/// projection-cache judgment).
#[derive(Debug, Clone, Copy)]
struct HostLink {
    host: HostExports,
}

// SAFETY: the ABI vtable contract allows require/emit/grant from any
// plugin thread, concurrently; the copy stays valid until this
// activation's `teardown` returns.
unsafe impl Send for HostLink {}

// SAFETY: sharing one copy only issues concurrent vtable calls, which the
// same contract explicitly allows.
unsafe impl Sync for HostLink {}

impl HostLink {
    const fn new(host: HostExports) -> Self {
        Self { host }
    }

    /// One synchronous require round trip with raw bytes out (the
    /// growable-buffer caller contract).
    fn require_raw(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let mut capacity = 4096usize;
        loop {
            let mut buffer = vec![0u8; capacity];
            let mut len = 0usize;
            // SAFETY: the copied vtable is live until teardown; the
            // buffer and length slots are valid for the call.
            let status = unsafe {
                (self.host.require)(
                    self.host.host_handle,
                    service.as_ptr(),
                    service.len(),
                    method,
                    payload.as_ptr(),
                    payload.len(),
                    buffer.as_mut_ptr(),
                    capacity,
                    &raw mut len,
                )
            };
            match status {
                STATUS_OK => {
                    if len > capacity {
                        return Err(format!("{service} reply length {len} exceeds its buffer"));
                    }
                    buffer.truncate(len);
                    return Ok(buffer);
                }
                STATUS_CAPACITY if capacity < MAX_REPLY_CAPACITY => {
                    capacity = (capacity * 2).min(MAX_REPLY_CAPACITY);
                }
                STATUS_CAPACITY => {
                    return Err(format!("{service} reply exceeds the 16 MiB ceiling"));
                }
                _ => {
                    let written = len.min(buffer.len());
                    return Err(String::from_utf8_lossy(&buffer[..written]).into_owned());
                }
            }
        }
    }

    /// One synchronous require round trip with JSON in and out.
    fn require(&self, service: &str, method: u32, request: &Value) -> Result<Value, String> {
        let bytes = serde_json::to_vec(request)
            .map_err(|error| format!("title provider request encode failed: {error}"))?;
        let reply = self.require_raw(service, method, &bytes)?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("title provider reply decode failed: {error}"))
    }

    /// One capability grant: the committed provider of `target_service`
    /// may require this activation's `granted_service` without a static
    /// inject (the fr-ptc D31 judgment; the title service's generation
    /// threads are the narrow participation this activation shares).
    fn grant(&self, target_service: &str, granted_service: &str) -> Result<(), String> {
        // SAFETY: the copied vtable is live until this activation's
        // teardown returns; both names are read-only byte strings for
        // the call's duration (the same contract as `require`/`emit`).
        let status = unsafe {
            (self.host.grant)(
                self.host.host_handle,
                target_service.as_ptr(),
                target_service.len(),
                granted_service.as_ptr(),
                granted_service.len(),
            )
        };
        if status == STATUS_OK {
            Ok(())
        } else {
            Err(format!(
                "grant {granted_service} to {target_service} failed with host status {status}"
            ))
        }
    }
}

/// The LLM generation seam over the outbound vtable (the dsh
/// `ctx.llm` faces collapsed to the pull trio plus the metadata read;
/// the fr-compaction judgment).
struct WireTitleStream {
    link: HostLink,
    /// This work's supersession flag (the dsh abort-signal probe; the
    /// drain loop honors the flip).
    cancel_flag: Option<Arc<AtomicBool>>,
}

/// One work's cancellation flag (the dsh `AbortController`'s wire carrier;
/// the cancel arm flips it, the drain loop honors it).
#[derive(Default)]
struct WorkFlags {
    flags: Mutex<HashMap<u64, Arc<AtomicBool>>>,
}

impl WorkFlags {
    fn flag(&self, work_id: u64) -> Arc<AtomicBool> {
        let mut flags = self.flags.lock().expect("work flags lock");
        Arc::clone(flags.entry(work_id).or_default())
    }

    fn retire(&self, work_id: u64) {
        self.flags.lock().expect("work flags lock").remove(&work_id);
    }
}

impl TitleLlmStream for WireTitleStream {
    fn resolve_model_info(
        &mut self,
        provider: &str,
        model: &str,
    ) -> Result<fr_llm::generation::WireModelInfo, String> {
        let reply = self.link.require(
            llm::SERVICE_NAME,
            llm::METHOD_RESOLVE_MODEL_INFO,
            &json!({ "provider": provider, "model": model }),
        )?;
        serde_json::from_value(reply).map_err(|error| format!("model info decode failed: {error}"))
    }

    fn begin(
        &mut self,
        request: fr_llm::generation::WireGenerateOptions,
    ) -> Result<String, String> {
        let request = fr_llm::generation::BeginRequest {
            request,
            prepared_id: None,
        };
        let reply = self.link.require(
            llm::SERVICE_NAME,
            llm::METHOD_BEGIN,
            &serde_json::to_value(request)
                .map_err(|error| format!("generate request encode failed: {error}"))?,
        )?;
        reply
            .get("generationId")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "llm begin reply carries no generationId".to_owned())
    }

    fn drain(&mut self, generation: &str) -> Result<fr_llm::generation::DrainReply, String> {
        if self
            .cancel_flag
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::SeqCst))
        {
            return Err("session-title-llm: title request was cancelled".to_owned());
        }
        let request = fr_llm::generation::DrainRequest {
            generation_id: generation.to_owned(),
        };
        let reply = self.link.require(
            llm::SERVICE_NAME,
            llm::METHOD_DRAIN,
            &serde_json::to_value(request)
                .map_err(|error| format!("drain request encode failed: {error}"))?,
        )?;
        serde_json::from_value(reply).map_err(|error| format!("drain reply decode failed: {error}"))
    }

    fn abort(&mut self, generation: &str) -> Result<(), String> {
        let request = fr_llm::generation::AbortRequest {
            generation_id: generation.to_owned(),
        };
        self.link.require(
            llm::SERVICE_NAME,
            llm::METHOD_ABORT,
            &serde_json::to_value(request)
                .map_err(|error| format!("abort request encode failed: {error}"))?,
        )?;
        Ok(())
    }
}

/// The session-log seam the exact auxiliary request record rides.
struct WireTitleLog {
    link: HostLink,
    session: String,
}

impl fr_session_title_llm::TitleLog for WireTitleLog {
    fn append(&self, event_type: &str, data: Value) -> Result<(), String> {
        self.link.require(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_APPEND,
            &json!({ "id": self.session, "type": event_type, "data": data }),
        )?;
        Ok(())
    }
}

/// One live activation's state.
struct ShellState {
    config: ProviderConfig,
    link: HostLink,
    cancel: Arc<WorkFlags>,
}

impl ShellState {
    /// The generate arm: one prepared auxiliary title request executed
    /// through the shared library, interpreted by this provider's
    /// stop-only acceptance.
    fn generate(&self, request: &Value) -> Result<Value, String> {
        let work_id = request
            .get("workId")
            .and_then(Value::as_u64)
            .ok_or_else(|| "title provider generate requires a workId".to_owned())?;
        let session = request
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| "title provider generate requires a sessionId".to_owned())?;
        let messages: Vec<fr_session_title::UserMessage> =
            serde_json::from_value(request.get("messages").cloned().unwrap_or(Value::Null))
                .map_err(|error| format!("title provider messages decode failed: {error}"))?;
        let first = messages
            .first()
            .ok_or_else(|| "first-prompt title provider requires one human message".to_owned())?;
        let logged_route: Option<fr_session_title_llm::SessionTitleModelIdentity> = request
            .get("route")
            .cloned()
            .filter(|route| !route.is_null())
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| format!("title provider route decode failed: {error}"))?;
        let mut stream = WireTitleStream {
            link: self.link,
            cancel_flag: Some(self.cancel.flag(work_id)),
        };
        let prepared = fr_session_title_llm::PreparedRequest {
            system: system_prompt_for(&self.config),
            input: frame_messages(std::slice::from_ref(first)),
            message_seqs: [first.seq].to_vec(),
            select_reasoning_effort,
        };
        let response = fr_session_title_llm::execute_session_title_llm(
            &mut stream,
            &WireTitleLog {
                link: self.link,
                session: session.to_owned(),
            },
            &self.config.execution,
            logged_route.as_ref(),
            session,
            PROVIDER_ID,
            &prepared,
        );
        self.cancel.retire(work_id);
        let response = response.map_err(|error| error.message)?;
        let title = title_from_response(&response, i64::MAX).map_err(|error| error.message)?;
        Ok(json!({
            "title": title,
            "messageSeqs": [first.seq],
            "model": response.model,
        }))
    }

    /// The cancel arm: flip one work's flag (the dsh abort signal half;
    /// best-effort by contract).
    fn cancel(&self, work_id: u64) {
        self.cancel.flag(work_id).store(true, Ordering::SeqCst);
    }

    /// The provider dispatch.
    fn serve(&self, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = serde_json::from_slice(payload)
            .map_err(|error| format!("title provider request must be JSON: {error}"))?;
        let reply = match method {
            METHOD_GENERATE => self.generate(&request)?,
            METHOD_CANCEL => {
                let work_id = request
                    .get("workId")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| "title provider cancel requires a workId".to_owned())?;
                self.cancel(work_id);
                json!({})
            }
            other => return Err(format!("unknown title provider method {other}")),
        };
        serde_json::to_vec(&reply)
            .map_err(|error| format!("title provider reply encode failed: {error}"))
    }
}

unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: same host buffer contract as the other shells.
    if unsafe { write_out(b"fr-session-title-first-prompt-llm", out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: same host buffer contract.
    if unsafe { write_out(DESCRIPTOR.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::os::raw::c_void {
    let host = if host.is_null() {
        None
    } else {
        // SAFETY: the vtable contract guarantees validity for this call.
        Some(unsafe { *host })
    };
    let config_bytes: &[u8] = if config.is_null() {
        b"null"
    } else {
        // SAFETY: the setup contract keeps `config` readable for the call.
        unsafe { std::slice::from_raw_parts(config, config_len) }
    };
    let Ok(config_value) = serde_json::from_slice::<Value>(config_bytes) else {
        return std::ptr::null_mut();
    };
    if fr_schema::validate_plugin_config("fr-session-title-first-prompt-llm", &config_value)
        .is_err()
    {
        return std::ptr::null_mut();
    }
    let Some(host) = host else {
        return std::ptr::null_mut();
    };
    let Ok(config) = resolve_provider_config(&config_value) else {
        return std::ptr::null_mut();
    };
    let link = HostLink::new(host);
    let cancel = Arc::new(WorkFlags::default());
    // The title service calls this activation's generate/cancel endpoints
    // on its generation threads: grant the service access before the
    // registration require can succeed into a live schedule (the mirror
    // of the service's own fold-relay grant; the dougong capability
    // carrier for the dsh registered closure).
    if link.grant("session-title", PROVIDER_SERVICE).is_err() {
        return std::ptr::null_mut();
    }
    // The activation-time registration (the dsh `ctx.sessionTitle.register`
    // with `automatic: 'first-prompt'`; the endpoint triple carries the
    // generate and cancel selectors).
    let registration = json!({
        "id": PROVIDER_ID,
        "automatic": "first-prompt",
        "endpoint": {
            "service": PROVIDER_SERVICE,
            "method": METHOD_GENERATE,
            "cancelMethod": METHOD_CANCEL,
        },
    });
    if link
        .require(
            session_title::SERVICE_NAME,
            session_title::METHOD_REGISTER,
            &registration,
        )
        .is_err()
    {
        return std::ptr::null_mut();
    }
    let state = ShellState {
        config,
        link,
        cancel,
    };
    Box::into_raw(Box::new(state)).cast::<std::os::raw::c_void>()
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
    // SAFETY: live handle per the export-table contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: valid for `in_len` readable bytes per the call contract.
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
    };
    match state.serve(method, payload) {
        Ok(reply) => {
            // SAFETY: host out-buffer contract.
            if unsafe { write_out(&reply, out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(message) => {
            // SAFETY: the error text rides the same out buffer.
            let _ = unsafe { write_out(message.as_bytes(), out, cap, out_len) };
            STATUS_FAILED
        }
    }
}

const unsafe extern "C" fn on_event(
    _handle: *mut std::os::raw::c_void,
    _event: u32,
    _mode: u32,
    _in_data: *const u8,
    _in_len: usize,
    _next_available: u32,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_FAILED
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

const unsafe extern "C" fn teardown(_handle: *mut std::os::raw::c_void) {
    // The registration dies with the activation (the service treats a
    // provider-gone transport failure as the dsh disposal half); no
    // plugin-owned threads to join — generations run on the caller's
    // thread.
}

/// The dylib export table.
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
