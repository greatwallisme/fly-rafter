//! The dylib plugin shell and the SDK entry loop.
//!
//! The shell carries the descriptor, the boot facts adoption that starts
//! the server exactly once (the readiness boundary: the host relays the
//! facts only after the tree join settles, so an `initialize` answered
//! here already observes a settled composition), the composition-event
//! relay into the notify bridge, and the teardown that stops the reader,
//! stops the bridge, and joins every plugin-owned thread.

use std::io::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use serde_json::{Value, json};

use crate::config::{self, Config};
use crate::engine::{Connection, Engine, StdioInbound, StdioWriter};
use crate::link::{HostLink, Link, Vtable};
use crate::notify;
use crate::server::Server;
use crate::wire::{
    EVENT_EXIT, PLUGIN_NAME, PROVIDED_STARTUP, STARTUP_METHOD_ADOPT_FACTS,
    STARTUP_METHOD_ANSWER_BEGIN, STARTUP_METHOD_ANSWER_CANCEL, STARTUP_METHOD_ANSWER_POLL,
    STARTUP_METHOD_DESCRIBE, STARTUP_METHOD_FACTS, descriptor_bytes,
};

/// The ABI version the artifact was built against.
pub(crate) const ABI_VERSION: u32 = dougong_abi::ABI_VERSION;

/// The shared server slot the entry thread fills and the event arms read.
pub(crate) type ServerSlot = Arc<Mutex<Option<Arc<Server>>>>;
/// The shared connection slot.
pub(crate) type ConnectionSlot = Arc<Mutex<Option<Arc<Connection>>>>;

/// The activation-owned state behind the opaque setup handle.
pub struct ShellState {
    link: HostLink,
    config: Config,
    facts: Mutex<Option<Value>>,
    server: ServerSlot,
    connection: ConnectionSlot,
    stop: Arc<AtomicBool>,
    main: Mutex<Option<std::thread::JoinHandle<()>>>,
    worker: Arc<Mutex<Option<std::thread::JoinHandle<()>>>>,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState").finish_non_exhaustive()
    }
}

/// Writes one diagnostic to stderr without the print-macro lint family.
fn warn(message: &str) {
    let mut err = std::io::stderr().lock();
    let _ = writeln!(err, "fr: sdk: {message}");
}

/// The parsed SDK entry invocation (the dsh sdk-app zero-option command:
/// help only, every argument refused).
#[derive(Debug, Default, PartialEq, Eq)]
struct Args {
    help: bool,
}

/// Parses the app argv the host relays in the boot facts.
fn parse_args(tokens: &[String]) -> Result<Args, String> {
    let mut parsed = Args::default();
    for flag in tokens {
        match flag.as_str() {
            "--help" | "-h" => parsed.help = true,
            other => return Err(format!("error: unknown option {other}")),
        }
    }
    Ok(parsed)
}

impl ShellState {
    /// Serves one `sdk-startup` method.
    fn serve(&self, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        match method {
            STARTUP_METHOD_DESCRIBE => Ok(json!({
                "name": PLUGIN_NAME,
                "service": PROVIDED_STARTUP,
                "abiVersion": ABI_VERSION,
            })
            .to_string()
            .into_bytes()),
            STARTUP_METHOD_ADOPT_FACTS => {
                let facts: Value = serde_json::from_slice(payload)
                    .map_err(|error| format!("facts document decode: {error}"))?;
                self.adopt(facts);
                Ok(json!({ "adopted": true }).to_string().into_bytes())
            }
            STARTUP_METHOD_FACTS => {
                let facts = self
                    .facts
                    .lock()
                    .ok()
                    .and_then(|slot| slot.clone())
                    .unwrap_or_else(|| json!({}));
                Ok(facts.to_string().into_bytes())
            }
            STARTUP_METHOD_ANSWER_BEGIN => {
                let request: Value = serde_json::from_slice(payload)
                    .map_err(|error| format!("answer-begin payload decode: {error}"))?;
                let kind = request
                    .get("kind")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "answer-begin payload requires kind".to_owned())?;
                let body = request
                    .get("payload")
                    .ok_or_else(|| "answer-begin payload requires payload".to_owned())?;
                let server = self.server.lock().ok().and_then(|slot| slot.clone());
                let Some(server) = server else {
                    let reply = if kind == fr_wire::sdk::ANSWER_KIND_APPROVAL {
                        json!({ "answer": "delegate" })
                    } else {
                        json!({ "delegate": true })
                    };
                    return Ok(json!({ "reply": reply }).to_string().into_bytes());
                };
                let reply = server.begin_answer(kind, body)?;
                Ok(reply.to_string().into_bytes())
            }
            STARTUP_METHOD_ANSWER_POLL => {
                let request: Value = serde_json::from_slice(payload)
                    .map_err(|error| format!("answer-poll payload decode: {error}"))?;
                let request_id = request
                    .get("requestId")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| "answer-poll payload requires requestId".to_owned())?;
                let server = self
                    .server
                    .lock()
                    .ok()
                    .and_then(|slot| slot.clone())
                    .ok_or_else(|| "SDK server is not running".to_owned())?;
                let reply = server.poll_answer(request_id)?;
                Ok(reply.to_string().into_bytes())
            }
            STARTUP_METHOD_ANSWER_CANCEL => {
                let request: Value = serde_json::from_slice(payload)
                    .map_err(|error| format!("answer-cancel payload decode: {error}"))?;
                let request_id = request
                    .get("requestId")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| "answer-cancel payload requires requestId".to_owned())?;
                let cause = request
                    .get("cause")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "answer-cancel payload requires cause".to_owned())?;
                let server = self
                    .server
                    .lock()
                    .ok()
                    .and_then(|slot| slot.clone())
                    .ok_or_else(|| "SDK server is not running".to_owned())?;
                let reply = server.cancel_answer(request_id, cause)?;
                Ok(reply.to_string().into_bytes())
            }
            other => Err(format!("fr-sdk provides no startup method {other}")),
        }
    }

    /// Stores the facts and starts the entry thread exactly once.
    fn adopt(&self, facts: Value) {
        if let Ok(mut slot) = self.facts.lock() {
            *slot = Some(facts.clone());
        }
        let Ok(mut main) = self.main.lock() else {
            return;
        };
        if main.is_some() {
            return;
        }
        let link = self.link;
        let config = self.config.clone();
        let stop = Arc::clone(&self.stop);
        let server_slot = Arc::clone(&self.server);
        let connection_slot = Arc::clone(&self.connection);
        let worker_slot = Arc::clone(&self.worker);

        let spawned = std::thread::Builder::new()
            .name("fr-sdk:main".to_owned())
            .spawn(move || {
                run_main(
                    link,
                    &config,
                    &facts,
                    stop,
                    &server_slot,
                    &connection_slot,
                    &worker_slot,
                );
            });
        match spawned {
            Ok(handle) => *main = Some(handle),
            Err(error) => {
                warn(&format!("server thread spawn failed: {error}"));
                Link::emit(&self.link, EVENT_EXIT, &json!({ "code": 1 }));
            }
        }
    }
}

/// The entry thread body: argv, transport, and the reading engine.
fn run_main(
    link: HostLink,
    config: &Config,
    facts: &Value,
    stop: Arc<AtomicBool>,
    server_slot: &ServerSlot,
    connection_slot: &ConnectionSlot,
    worker_slot: &Mutex<Option<std::thread::JoinHandle<()>>>,
) {
    let tokens: Vec<String> = facts
        .pointer("/app/argv")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let usage = crate::wire::usage(&config.profile);
    let invocation = match parse_args(&tokens) {
        Ok(invocation) => invocation,
        Err(message) => {
            warn(&message);
            let mut err = std::io::stderr().lock();
            let _ = writeln!(err, "{usage}");
            Link::emit(&link, EVENT_EXIT, &json!({ "code": 1 }));
            return;
        }
    };
    if invocation.help {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(usage.as_bytes());
        let _ = out.flush();
        Link::emit(&link, EVENT_EXIT, &json!({ "code": 0 }));
        return;
    }
    let connection = Arc::new(Connection::new(Arc::new(StdioWriter)));
    let server = Arc::new(Server::new(
        Arc::new(link) as Arc<dyn Link>,
        Arc::clone(&connection),
        config,
    ));
    // The notify worker starts before the engine: early events mirror
    // into the bridge the moment the reader runs.
    let worker = notify::spawn(Arc::clone(&server));
    if let Ok(mut slot) = worker_slot.lock() {
        *slot = worker;
    }
    if let Ok(mut slot) = server_slot.lock() {
        *slot = Some(Arc::clone(&server));
    }
    if let Ok(mut slot) = connection_slot.lock() {
        *slot = Some(Arc::clone(&connection));
    }
    let engine = Engine::new(connection, server, Box::new(StdioInbound::default()), stop);
    let code = engine.run();
    Link::emit(&link, EVENT_EXIT, &json!({ "code": code }));
}

// ---- The C-ABI export implementations ----

/// Writes the plugin display name.
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
pub(crate) unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host buffer contract.
    unsafe { crate::link::write_plugin_name(out, cap, len) }
}

/// Writes the static descriptor.
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
pub(crate) unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host buffer contract.
    if unsafe { write_out(descriptor_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// The activation entry: validates the row config against the rail and
/// boxes the shell state.
///
/// # Safety
///
/// The vtable pointer is the host's setup contract, valid for the call.
pub(crate) unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::ffi::c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: the host exports pointer is valid for the duration of setup.
    let vtable = unsafe { *host };
    let config_bytes: &[u8] = if config.is_null() {
        b"null"
    } else {
        // SAFETY: the setup contract keeps `config` readable.
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let Ok(value) = serde_json::from_slice::<Value>(config_bytes) else {
        return std::ptr::null_mut();
    };
    let section = config::row_section(&value);
    if fr_schema::validate_plugin_config(PLUGIN_NAME, &section).is_err() {
        return std::ptr::null_mut();
    }
    let Ok(config) = Config::parse(&value) else {
        return std::ptr::null_mut();
    };
    Box::into_raw(Box::new(ShellState {
        link: HostLink {
            vtable: Vtable(vtable),
        },
        config,
        facts: Mutex::new(None),
        server: Arc::new(Mutex::new(None)),
        connection: Arc::new(Mutex::new(None)),
        stop: Arc::new(AtomicBool::new(false)),
        main: Mutex::new(None),
        worker: Arc::new(Mutex::new(None)),
    }))
    .cast::<std::ffi::c_void>()
}

/// The service call entry.
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
pub(crate) unsafe extern "C" fn call(
    handle: *mut std::ffi::c_void,
    method: u32,
    payload: *const u8,
    payload_len: usize,
    out: *mut u8,
    cap: usize,
    len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: the handle came from this plugin's setup and outlives the
    // call; the payload slice borrows the caller's bytes for the call.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let bytes = if payload.is_null() {
        &[]
    } else {
        // SAFETY: the caller contract keeps the payload readable.
        unsafe { fr_host_link::read_host_slice(payload, payload_len) }
    };
    let reply = match state.serve(method, bytes) {
        Ok(reply) => reply,
        Err(text) => {
            let body = json!({ "error": text }).to_string();
            // SAFETY: the host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, len) };
            return STATUS_FAILED;
        }
    };
    // SAFETY: the host buffer contract.
    if unsafe { write_out(&reply, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// The event entry: decodes one listened composition event into the
/// notify bridge (never blocks, never requires: the arms only enqueue).
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
pub(crate) unsafe extern "C" fn on_event(
    handle: *mut std::ffi::c_void,
    event: u32,
    _mode: u32,
    payload: *const u8,
    payload_len: usize,
    _next_available: u32,
    _out: *mut u8,
    _cap: usize,
    _len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: live handle per the export-table contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let bytes = if payload.is_null() {
        &[]
    } else {
        // SAFETY: the caller contract keeps the payload readable.
        unsafe { fr_host_link::read_host_slice(payload, payload_len) }
    };
    let server = state.server.lock().ok().and_then(|slot| slot.clone());
    if let Some(server) = server
        && let Some(job) = notify::decode_job(event, bytes)
    {
        if let notify::Job::SessionDisposed { session_id } = &job {
            server.mark_session_disposed_now(session_id);
        }
        server.enqueue(job);
    }
    STATUS_OK
}

/// The deferred-continuation entry: unused (no waterfall listeners).
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
pub(crate) const unsafe extern "C" fn on_next(
    _handle: *mut std::ffi::c_void,
    _event: u32,
    _chain_status: i32,
    _data: *const u8,
    _len: usize,
    _out: *mut u8,
    _cap: usize,
    _len_out: *mut usize,
) -> i32 {
    STATUS_OK
}

/// The teardown entry: stop the reader, run the single-flight server
/// shutdown (the session drain and the bridge stop), and join every
/// plugin-owned thread.
///
/// # Safety
///
/// The handle is this plugin's own setup product, taken back exactly
/// once.
pub(crate) unsafe extern "C" fn teardown(handle: *mut std::ffi::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle came from this plugin's setup and is consumed
    // exactly once here.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    state.stop.store(true, Ordering::Release);
    if let Ok(server) = state.server.lock()
        && let Some(server) = server.as_ref()
    {
        let _ = server.shutdown();
    }
    if let Ok(connection) = state.connection.lock()
        && let Some(connection) = connection.as_ref()
    {
        connection.close();
    }
    // The server's shutdown closed the job channel; the notify worker
    // drains its queue and exits.
    let worker = state.worker.lock().ok().and_then(|mut slot| slot.take());
    if let Some(worker) = worker {
        let _ = worker.join();
    }
    let main = state.main.lock().ok().and_then(|mut slot| slot.take());
    if let Some(main) = main {
        let _ = main.join();
    }
}

#[cfg(test)]
mod tests {
    use super::{Args, parse_args};

    #[test]
    fn help_flags_are_accepted_and_every_other_token_is_refused() {
        assert_eq!(
            parse_args(&["--help".to_owned()]).expect("help"),
            Args { help: true }
        );
        assert_eq!(
            parse_args(&["-h".to_owned()]).expect("help"),
            Args { help: true }
        );
        assert_eq!(parse_args(&[]).expect("empty"), Args::default());
        let error = parse_args(&["--model".to_owned()]).expect_err("unknown");
        assert!(error.contains("unknown option --model"), "{error}");
    }
}
