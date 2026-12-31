//! The dylib plugin shell of the first-prompt title provider.
//!
//! Descriptor, activation-time registration with the session-title
//! service, the LLM and log seams over the outbound vtable, and the
//! generate/cancel serve arms. The provider owns its reasoning selection
//! and output interpretation; the execution policy rides the shared
//! library.

use fr_host_link::HostLink;

trait HostLinkJsonExt {
    fn require_json(&self, service: &str, method: u32, request: &Value) -> Result<Value, String>;
}

impl HostLinkJsonExt for HostLink {
    fn require_json(&self, service: &str, method: u32, request: &Value) -> Result<Value, String> {
        let bytes = serde_json::to_vec(request)
            .map_err(|error| format!("{} request encode failed: {error}", "title provider"))?;
        let reply = self.require_raw(service, method, &bytes)?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("{} reply decode failed: {error}", "title provider"))
    }
}

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use fr_session_title_llm::TitleLlmStream;
use fr_wire::services::auxiliary_model;
use fr_wire::services::llm;
use fr_wire::services::session_persistence;
use fr_wire::services::session_title;

use crate::provider::{
    ProviderConfig, frame_messages, resolve_provider_config, system_prompt_for, title_from_response,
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

/// The descriptor the loader consumes: provides the provider service,
/// injects the title seam plus the LLM and session faces (the dsh inject
/// `[sessionTitle, llm, sessions]` verbatim mapping).
const DESCRIPTOR: &str = concat!(
    "{\"name\":\"fr-session-title-first-prompt-llm\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"fr-session-title-provider\"],\"inject\":[\"session-title\",",
    "\"llm\",\"session-persistence\",\"auxiliaryModel\"]}"
);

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
        let mut flags = self
            .flags
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Arc::clone(flags.entry(work_id).or_default())
    }

    fn retire(&self, work_id: u64) {
        self.flags
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&work_id);
    }
}

/// Parses one auxiliary-model refusal body into the coded title error.
fn title_error_from_body(body: &[u8]) -> fr_session_title_llm::TitleLlmError {
    let raw = String::from_utf8_lossy(body);
    let parsed: Option<Value> = serde_json::from_str(&raw).ok();
    let message = parsed
        .as_ref()
        .and_then(|doc| doc.pointer("/error/message"))
        .and_then(Value::as_str)
        .or_else(|| {
            parsed
                .as_ref()
                .and_then(|doc| doc.get("error"))
                .and_then(Value::as_str)
        })
        .map_or_else(|| raw.into_owned(), str::to_owned);
    let code = parsed
        .as_ref()
        .and_then(|doc| doc.pointer("/error/code"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    fr_session_title_llm::TitleLlmError { message, code }
}

impl TitleLlmStream for WireTitleStream {
    fn resolve_route(
        &mut self,
        primary: Option<&fr_session_title_llm::SessionTitleModelIdentity>,
    ) -> Result<fr_session_title_llm::TitleRoute, fr_session_title_llm::TitleLlmError> {
        let primary = primary.map(|route| {
            json!({
                "provider": route.provider,
                "model": route.model,
            })
        });
        let request = json!({
            "task": "session-title",
            "defaultModel": "auxiliary",
            "defaultEffort": "lowest",
            "primary": primary,
        });
        let bytes =
            serde_json::to_vec(&request).map_err(|error| fr_session_title_llm::TitleLlmError {
                message: format!("auxiliary model request encode failed: {error}"),
                code: None,
            })?;
        match self.link.require_status(
            auxiliary_model::SERVICE_NAME,
            auxiliary_model::METHOD_SELECT,
            &bytes,
        ) {
            Ok(reply) => {
                let doc: Value = serde_json::from_slice(&reply).map_err(|error| {
                    fr_session_title_llm::TitleLlmError {
                        message: format!("auxiliary model reply decode failed: {error}"),
                        code: None,
                    }
                })?;
                let route = doc.get("route").cloned().unwrap_or(Value::Null);
                let provider = route
                    .get("provider")
                    .and_then(Value::as_str)
                    .ok_or_else(|| fr_session_title_llm::TitleLlmError {
                        message: "auxiliary model reply carries no provider".to_owned(),
                        code: None,
                    })?;
                let model = route.get("model").and_then(Value::as_str).ok_or_else(|| {
                    fr_session_title_llm::TitleLlmError {
                        message: "auxiliary model reply carries no model".to_owned(),
                        code: None,
                    }
                })?;
                let reasoning_effort = doc
                    .get("reasoningEffort")
                    .and_then(Value::as_str)
                    .map(|effort| fr_wire::ReasoningEffortId::new(effort.to_owned()));
                Ok(fr_session_title_llm::TitleRoute {
                    provider: provider.to_owned(),
                    model: model.to_owned(),
                    reasoning_effort,
                })
            }
            Err((_status, body)) => Err(title_error_from_body(&body)),
        }
    }

    fn begin(
        &mut self,
        request: fr_llm::generation::WireGenerateOptions,
    ) -> Result<String, String> {
        let request = fr_llm::generation::BeginRequest {
            request,
            prepared_id: None,
        };
        let reply = self.link.require_json(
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
        let reply = self.link.require_json(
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
        self.link.require_json(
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
        self.link.require_json(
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

/// The auxiliary-model task declaration (the dsh `bindSessionTitleModel`
/// descriptor: builtin page, title privacy notice, localized label).
fn task_descriptor() -> Value {
    json!({
        "id": "session-title",
        "defaultModel": "auxiliary",
        "defaultEffort": "lowest",
        "notice": "sessionLog",
        "label": {
            "en": "Session titles",
            "zh": "会话标题",
            "ja": "セッションのタイトル",
            "de": "Sitzungstitel",
            "es": "Títulos de sesión",
            "fr": "Titres de session",
            "pt": "Títulos de sessão",
            "ru": "Названия сессий",
        },
    })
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
        unsafe { fr_host_link::read_host_slice(config, config_len) }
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
    if link
        .grant(
            fr_wire::services::session_title::SERVICE_NAME,
            PROVIDER_SERVICE,
        )
        .is_err()
    {
        return std::ptr::null_mut();
    }
    // The auxiliary-model slot declaration: the release-by-owner watch is
    // recorded before the registrations so a failed setup rolls the
    // declaration back, then the task declares its policy (the dsh
    // `bindSessionTitleModel` descriptor).
    if link
        .watch(
            auxiliary_model::SERVICE_NAME,
            auxiliary_model::METHOD_RELEASE_BY_OWNER,
        )
        .is_err()
    {
        return std::ptr::null_mut();
    }
    let Ok(task_bytes) = serde_json::to_vec(&task_descriptor()) else {
        return std::ptr::null_mut();
    };
    if let Err((_status, body)) = link.require_status(
        auxiliary_model::SERVICE_NAME,
        auxiliary_model::METHOD_REGISTER_TASK,
        &task_bytes,
    ) {
        use std::io::Write as _;
        let _ = writeln!(
            std::io::stderr(),
            "fr: fr-session-title-first-prompt-llm: auxiliary task registration failed: {}",
            String::from_utf8_lossy(&body)
        );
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
        .require_json(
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
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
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
