// Rust guideline compliant 2026-12-19
//! Remote subprocess and terminal operation mapping over the `'ssh'`
//! service.

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use fr_shell::subprocess::{Outcome, OutputCollector, OutputRead, PipeChannel};
use fr_ssh::connection::StreamAddress;
use fr_ssh::protocol::{RpcError, RpcPeer};
use fr_ssh::schemas::{
    Done, OutputSnapshot, Prepared, SpawnRequest, SpawnStdio, StreamEndpoint, TerminalRequest,
    output_snapshot_frame_limit,
};
use fr_ssh::security::{
    SecureReader, SecureStream, SecureWriter, client_handshake, decode_capability,
};
use fr_wire::base64::{decode_base64, encode_base64};
use fr_wire::services::subprocess_ssh as face;
use serde_json::{Value, json};

/// The synchronous helper-operation bridge provider plugins receive from
/// their `'ssh'` service grant.
pub type SshRequester = Arc<dyn Fn(&str, Value, bool) -> Result<Value, RpcError> + Send + Sync>;
/// The stream-forwarding address preparer.
pub type StreamPreparer =
    Arc<dyn Fn(&StreamEndpoint) -> Result<StreamAddress, RpcError> + Send + Sync>;
/// The stream-forwarding cleanup callback.
pub type StreamReleaser = Arc<dyn Fn(&str) + Send + Sync>;

const STREAM_HANDSHAKE_TIMEOUT_MS: u64 = 30_000;

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the caller validates a positive finite millisecond bound below the i32 timer ceiling"
)]
fn milliseconds_u64(value: f64, field: &str) -> Result<u64, RpcError> {
    if !value.is_finite() || value <= 0.0 || value > 2_147_483_647.0 {
        return Err(RpcError::new(format!(
            "{field} must be a positive millisecond bound"
        )));
    }
    Ok(value.round() as u64)
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the caller validates a positive finite millisecond bound"
)]
fn wait_milliseconds(value: f64, field: &str) -> Result<u64, RpcError> {
    if !value.is_finite() || value <= 0.0 || value > 2_147_483_647.0 {
        return Err(RpcError::new(format!(
            "{field} must be a positive millisecond bound"
        )));
    }
    // Node's timer floor: a sub-millisecond delay schedules 1 ms.
    Ok((value.round() as u64).max(1))
}

const MAX_TERMINAL_RETAIN: usize = 4 * 1024 * 1024;

struct CollectorState {
    collector: OutputCollector,
    base: u64,
    total: u64,
    finalized: bool,
    spill_path: Option<String>,
}

struct RemoteCollector {
    max_bytes: u64,
    inner: Mutex<CollectorState>,
    ready: Condvar,
}

impl std::fmt::Debug for RemoteCollector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteCollector")
            .field("max_bytes", &self.max_bytes)
            .finish_non_exhaustive()
    }
}

impl RemoteCollector {
    fn new(max_bytes: u64) -> Self {
        Self {
            max_bytes,
            inner: Mutex::new(CollectorState {
                collector: OutputCollector::new(max_bytes, "remote", None),
                base: 0,
                total: 0,
                finalized: false,
                spill_path: None,
            }),
            ready: Condvar::new(),
        }
    }

    fn update(
        &self,
        snapshot: &OutputSnapshot,
        final_snapshot: bool,
        spill_path: Option<String>,
    ) -> Result<(), RpcError> {
        let bytes = decode_base64(&snapshot.tail).map_err(|_error| {
            RpcError::new("SSH helper returned invalid collected output coordinates")
        })?;
        if bytes.len() as u64 > self.max_bytes || snapshot.total_bytes < bytes.len() as u64 {
            return Err(RpcError::new(
                "SSH helper returned invalid collected output coordinates",
            ));
        }
        let mut state = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if state.finalized {
            return Ok(());
        }
        if snapshot.total_bytes < state.total {
            return Err(RpcError::new("SSH helper rewound collected output"));
        }
        state.finalized = final_snapshot;
        let collector = OutputCollector::new(self.max_bytes, "remote", None);
        collector.push(&bytes);
        state.collector = collector;
        state.base = snapshot.total_bytes - bytes.len() as u64;
        state.total = snapshot.total_bytes;
        if let Some(path) = spill_path {
            state.spill_path = Some(path);
        } else if final_snapshot {
            state.spill_path = None;
        }
        drop(state);
        self.ready.notify_all();
        Ok(())
    }

    fn read_state(state: &CollectorState, offset: u64) -> OutputRead {
        Self::read_state_bounded(state, offset, usize::MAX)
    }

    fn read_state_bounded(state: &CollectorState, offset: u64, max_bytes: usize) -> OutputRead {
        if offset < state.base {
            let read = state.collector.read_from_bounded(0, max_bytes);
            OutputRead {
                text: read.text,
                next_offset: state.base.saturating_add(read.next_offset),
                lossy: true,
                spill_path: state.spill_path.clone(),
            }
        } else {
            let read = state
                .collector
                .read_from_bounded(offset - state.base, max_bytes);
            OutputRead {
                text: read.text,
                next_offset: read.next_offset + state.base,
                lossy: read.lossy,
                spill_path: state.spill_path.clone(),
            }
        }
    }

    fn read_from(&self, offset: u64) -> OutputRead {
        let state = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        Self::read_state(&state, offset)
    }

    fn read_with_raw(&self, offset: u64) -> (OutputRead, (Vec<u8>, u64)) {
        let state = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let read = Self::read_state(&state, offset);
        let (bytes, _) = state.collector.snapshot_bytes();
        (read, (bytes, state.base))
    }

    fn wait_for_growth_bounded(
        &self,
        from: u64,
        wait_from: u64,
        max_bytes: usize,
        timeout: Duration,
    ) -> (OutputRead, bool) {
        let deadline = Instant::now() + timeout;
        let mut state = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        while state.total <= wait_from && !state.finalized {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let (next, _wait) = self
                .ready
                .wait_timeout(state, remaining)
                .unwrap_or_else(PoisonError::into_inner);
            state = next;
        }
        let sealed = state.finalized;
        let read = Self::read_state_bounded(&state, from, max_bytes);
        drop(state);
        (read, sealed)
    }
}

enum StdinCommand {
    Write(Vec<u8>),
    Close,
}

#[derive(Debug, Default)]
struct HandleState {
    outcome: Option<Outcome>,
    error: Option<RpcError>,
    settled: bool,
    quiescent: bool,
    kill_reason: Option<String>,
    /// The terminal output stream pump reached EOF (all bytes retained).
    output_done: bool,
}

struct RemoteHandle {
    remote_id: String,
    stdin_enabled: bool,
    stdin_sender: Mutex<Option<SyncSender<StdinCommand>>>,
    collectors: HashMap<&'static str, Arc<RemoteCollector>>,
    /// The streamed (`pipe`) raw output channels, keyed by stream name.
    pipes: Mutex<HashMap<&'static str, Arc<PipeChannel>>>,
    state: Mutex<HandleState>,
    ready: Condvar,
    tokens: Mutex<Vec<String>>,
}

impl std::fmt::Debug for RemoteHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteHandle")
            .field("remote_id", &self.remote_id)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Default)]
struct TerminalOutput {
    bytes: Vec<u8>,
    total: u64,
}

struct TerminalRecord {
    remote_id: String,
    output: Mutex<TerminalOutput>,
    state: Mutex<HandleState>,
    ready: Condvar,
    tokens: Mutex<Vec<String>>,
}

impl std::fmt::Debug for TerminalRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerminalRecord")
            .field("remote_id", &self.remote_id)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Default)]
enum StdinKind {
    #[default]
    Ignore,
    Data(String),
    Stream,
}

#[derive(Debug, Default)]
enum OutputKind {
    #[default]
    Inherit,
    Pipe,
    Collect {
        max_bytes: u64,
        spill: Option<u64>,
    },
}

fn parse_stdin(value: Option<&Value>) -> Result<StdinKind, RpcError> {
    let Some(value) = value else {
        return Ok(StdinKind::Ignore);
    };
    if value.as_str() == Some("ignore") {
        return Ok(StdinKind::Ignore);
    }
    if let Some(object) = value.as_object() {
        if object.get("stream").and_then(Value::as_bool) == Some(true) {
            return Ok(StdinKind::Stream);
        }
        if let Some(data) = object.get("data").and_then(Value::as_str) {
            return Ok(StdinKind::Data(data.to_owned()));
        }
    }
    Err(RpcError::new("invalid stdio.stdin disposition"))
}

fn parse_output(value: Option<&Value>, field: &str) -> Result<OutputKind, RpcError> {
    let Some(value) = value else {
        return Ok(OutputKind::Inherit);
    };
    if value.as_str() == Some("inherit") {
        return Ok(OutputKind::Inherit);
    }
    if value.as_str() == Some("pipe") {
        return Ok(OutputKind::Pipe);
    }
    if let Some(object) = value.as_object()
        && let Some(max_bytes) = object
            .get("max_bytes")
            .or_else(|| object.get("maxBytes"))
            .and_then(Value::as_u64)
    {
        let spill = object
            .get("spill")
            .and_then(Value::as_object)
            .and_then(|spill| {
                spill
                    .get("max_bytes")
                    .or_else(|| spill.get("maxBytes"))
                    .and_then(Value::as_u64)
            });
        return Ok(OutputKind::Collect { max_bytes, spill });
    }
    Err(RpcError::new(format!(
        "invalid stdio.{field} output disposition"
    )))
}

fn parse_spawn_payload(
    payload: &Value,
) -> Result<(SpawnRequest, OutputKind, OutputKind, StdinKind), RpcError> {
    let argv: Vec<String> = payload
        .get("argv")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|error| RpcError::new(format!("spawn argv: {error}")))?
        .ok_or_else(|| RpcError::new("spawn requires argv"))?;
    let cwd = payload
        .get("cwd")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::new("spawn requires cwd"))?
        .to_owned();
    let grace_ms = payload
        .get("grace_ms")
        .or_else(|| payload.get("graceMs"))
        .and_then(Value::as_f64)
        .ok_or_else(|| RpcError::new("spawn requires grace_ms"))?;
    let grace_ms = milliseconds_u64(grace_ms, "spawn grace_ms")?;
    let stdio = payload
        .get("stdio")
        .ok_or_else(|| RpcError::new("spawn requires stdio"))?;
    let stdin_kind = parse_stdin(stdio.get("stdin"))?;
    let stdout_kind = parse_output(stdio.get("stdout"), "stdout")?;
    let stderr_kind = parse_output(stdio.get("stderr"), "stderr")?;
    let env: Option<BTreeMap<String, Option<String>>> = match payload.get("env") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            serde_json::from_value(value.clone())
                .map_err(|error| RpcError::new(format!("spawn env: {error}")))?,
        ),
    };
    let stdin_wire = match &stdin_kind {
        StdinKind::Ignore => json!("ignore"),
        StdinKind::Data(data) => json!({ "data": data }),
        StdinKind::Stream => json!("pipe"),
    };
    let output_wire = |kind: &OutputKind| -> Value {
        match kind {
            OutputKind::Inherit => json!("inherit"),
            OutputKind::Pipe => json!("pipe"),
            OutputKind::Collect { max_bytes, spill } => {
                let mut object = json!({ "maxBytes": max_bytes });
                if let Some(spill) = spill {
                    object["spill"] = json!({ "maxBytes": spill });
                }
                object
            }
        }
    };
    let request = SpawnRequest {
        argv,
        cwd,
        env,
        grace_ms,
        stdio: Some(SpawnStdio {
            stdin: stdin_wire,
            stdout: output_wire(&stdout_kind),
            stderr: output_wire(&stderr_kind),
            control: None,
        }),
        terminal: None,
    };
    Ok((request, stdout_kind, stderr_kind, stdin_kind))
}

fn connect_endpoint(
    endpoint: &StreamEndpoint,
    prepare: &StreamPreparer,
    release: &StreamReleaser,
    timeout_ms: u64,
) -> Result<(SecureStream, String), RpcError> {
    let address = prepare(endpoint)?;
    let capability = match decode_capability(&endpoint.capability) {
        Ok(capability) => capability,
        Err(error) => {
            release(&address.token);
            return Err(RpcError::new(error));
        }
    };
    let raw = match UnixStream::connect(&address.path) {
        Ok(raw) => raw,
        Err(error) => {
            release(&address.token);
            return Err(RpcError::new(format!("SSH stream connect failed: {error}")));
        }
    };
    match client_handshake(&raw, &capability, Duration::from_millis(timeout_ms)) {
        Ok(secure) => Ok((secure, address.token)),
        Err(error) => {
            release(&address.token);
            Err(RpcError::new(error))
        }
    }
}

/// The fr-owned remote subprocess provider service.
pub struct SshProcessService {
    requester: SshRequester,
    prepare_stream: StreamPreparer,
    release_stream: StreamReleaser,
    handles: Mutex<HashMap<String, Arc<RemoteHandle>>>,
    terminals: Mutex<HashMap<String, Arc<TerminalRecord>>>,
    timeout_ms: u64,
}

impl std::fmt::Debug for SshProcessService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SshProcessService").finish_non_exhaustive()
    }
}

impl SshProcessService {
    /// Builds the provider over the helper and stream bridges.
    #[must_use]
    pub fn new(
        requester: SshRequester,
        prepare_stream: StreamPreparer,
        release_stream: StreamReleaser,
    ) -> Self {
        Self {
            requester,
            prepare_stream,
            release_stream,
            handles: Mutex::new(HashMap::new()),
            terminals: Mutex::new(HashMap::new()),
            timeout_ms: STREAM_HANDSHAKE_TIMEOUT_MS,
        }
    }

    fn call(&self, method: &str, params: Value, wait: bool) -> Result<Value, RpcError> {
        (self.requester)(method, params, wait)
    }

    /// Serves one `'subprocess-ssh'` method.
    ///
    /// # Errors
    ///
    /// Returns mapping, remote-operation or native-cleanup failures.
    pub fn serve(&self, method: u32, request: &Value) -> Result<Value, RpcError> {
        match method {
            face::METHOD_DESCRIBE => Ok(json!({
                "plugin": "fr-subprocess-ssh",
                "service": face::SERVICE_NAME,
                "methods": [
                    "describe", "spawn", "read", "wait", "terminate", "resolveExecutable",
                    "write", "closeStdin", "waitOutput", "readStream", "dispose", "hostExit",
                    "terminalEnvironment", "terminalSpawn", "terminalWrite", "terminalResize",
                    "terminalInspect", "terminalActivity", "terminalSignal", "terminalTerminate",
                    "terminalDone", "terminalRead",
                ],
            })),
            face::METHOD_SPAWN => self.spawn(request),
            face::METHOD_READ => self.read(request),
            face::METHOD_WAIT => self.wait(request),
            face::METHOD_TERMINATE => self.terminate(request),
            face::METHOD_RESOLVE_EXECUTABLE => self.resolve_executable(request),
            face::METHOD_WRITE => self.write_stdin(request, false),
            face::METHOD_CLOSE_STDIN => self.write_stdin(request, true),
            face::METHOD_WAIT_OUTPUT => self.wait_output(request),
            face::METHOD_READ_STREAM => self.read_stream(request),
            face::METHOD_DISPOSE => self.dispose(request),
            face::METHOD_HOST_EXIT => Ok(self.host_exit()),
            face::METHOD_TERMINAL_ENVIRONMENT => self.terminal_environment(),
            face::METHOD_TERMINAL_SPAWN => self.terminal_spawn(request),
            face::METHOD_TERMINAL_WRITE => self.terminal_request(request, "write"),
            face::METHOD_TERMINAL_RESIZE => self.terminal_resize(request),
            face::METHOD_TERMINAL_INSPECT => self.terminal_request(request, "inspect"),
            face::METHOD_TERMINAL_ACTIVITY => self.terminal_request(request, "activity"),
            face::METHOD_TERMINAL_SIGNAL => self.terminal_request(request, "signal"),
            face::METHOD_TERMINAL_TERMINATE => self.terminal_terminate(request),
            face::METHOD_TERMINAL_DONE => self.terminal_done(request),
            face::METHOD_TERMINAL_READ => self.terminal_read(request),
            other => Err(RpcError::new(format!(
                "unknown subprocess-ssh method {other}"
            ))),
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the spawn arm mirrors dsh subprocess-ssh RemoteProcess construction one step per channel"
    )]
    fn spawn(&self, request: &Value) -> Result<Value, RpcError> {
        let (spawn_request, stdout_kind, stderr_kind, stdin_kind) = parse_spawn_payload(request)?;
        let payload = serde_json::to_value(&spawn_request)
            .map_err(|error| RpcError::new(format!("spawn request encode failed: {error}")))?;
        let prepared: Prepared =
            serde_json::from_value(self.call("process.prepare", payload, false)?)
                .map_err(|error| RpcError::new(format!("prepared process: {error}")))?;
        let remote_id = prepared.id.clone();
        let mut tokens = Vec::new();
        let mut collector_map: HashMap<&'static str, Arc<RemoteCollector>> = HashMap::new();
        let mut pipe_map: HashMap<&'static str, Arc<PipeChannel>> = HashMap::new();
        let mut stdin_sender: Option<SyncSender<StdinCommand>> = None;
        let cleanup = |tokens: &[String]| {
            for token in tokens {
                (self.release_stream)(token);
            }
        };
        let setup = (|| -> Result<(), RpcError> {
            for (name, kind) in [("stdout", &stdout_kind), ("stderr", &stderr_kind)] {
                let endpoint = if let Some(endpoint) = prepared.streams.get(name) {
                    endpoint.clone()
                } else {
                    if matches!(kind, OutputKind::Collect { .. } | OutputKind::Pipe) {
                        return Err(RpcError::new(format!(
                            "SSH prepared process omitted the {name} stream"
                        )));
                    }
                    continue;
                };
                let (secure, token) = connect_endpoint(
                    &endpoint,
                    &self.prepare_stream,
                    &self.release_stream,
                    self.timeout_ms,
                )?;
                tokens.push(token);
                let (reader, writer) = secure.split();
                match kind {
                    OutputKind::Collect { max_bytes, .. } => {
                        let collector = Arc::new(RemoteCollector::new(*max_bytes));
                        collector_map.insert(name, Arc::clone(&collector));
                        let handler_collector = Arc::clone(&collector);
                        let handler: fr_ssh::protocol::RequestHandler =
                            Arc::new(move |method, params, _token| {
                                if method != "snapshot" {
                                    return Err(RpcError::new(
                                        "Unexpected SSH output-stream operation",
                                    ));
                                }
                                let snapshot: OutputSnapshot = serde_json::from_value(params)
                                    .map_err(|error| {
                                        RpcError::new(format!("snapshot decode failed: {error}"))
                                    })?;
                                handler_collector.update(&snapshot, false, None)?;
                                Ok(Value::Null)
                            });
                        let _peer = RpcPeer::new(
                            Box::new(reader),
                            Box::new(writer),
                            output_snapshot_frame_limit(*max_bytes),
                            1,
                            Some(handler),
                        );
                    }
                    OutputKind::Pipe => {
                        // The helper pumps the raw pipe bytes over the
                        // stream; the bounded channel holds one chunk in
                        // flight (backpressure) and answers `readStream`.
                        let channel = PipeChannel::spawn(reader, name).map_err(RpcError::new)?;
                        pipe_map.insert(name, channel);
                        drop(writer);
                    }
                    OutputKind::Inherit => {
                        let mut reader = reader;
                        let target_name = name;
                        let _ignored = std::thread::Builder::new()
                            .name(format!("fr-subprocess-ssh-inherit-{target_name}"))
                            .spawn(move || {
                                let mut buffer = vec![0_u8; 65_536];
                                loop {
                                    match reader.read(&mut buffer) {
                                        Ok(0) | Err(_) => break,
                                        Ok(count) => {
                                            if target_name == "stdout" {
                                                let mut out = std::io::stdout().lock();
                                                if out.write_all(&buffer[..count]).is_err() {
                                                    break;
                                                }
                                                let _ = out.flush();
                                            } else {
                                                let mut err = std::io::stderr().lock();
                                                if err.write_all(&buffer[..count]).is_err() {
                                                    break;
                                                }
                                                let _ = err.flush();
                                            }
                                        }
                                    }
                                }
                            });
                    }
                }
            }
            let stdin_enabled = matches!(stdin_kind, StdinKind::Stream);
            if stdin_enabled {
                let endpoint = prepared.streams.get("stdin").ok_or_else(|| {
                    RpcError::new("SSH prepared process omitted the stdin stream")
                })?;
                let (secure, token) = connect_endpoint(
                    endpoint,
                    &self.prepare_stream,
                    &self.release_stream,
                    self.timeout_ms,
                )?;
                tokens.push(token);
                let (_reader, mut writer) = secure.split();
                let (sender, receiver) = std::sync::mpsc::sync_channel::<StdinCommand>(4);
                let _ignored = std::thread::Builder::new()
                    .name("fr-subprocess-ssh-stdin".to_owned())
                    .spawn(move || stdin_pump(&receiver, &mut writer));
                stdin_sender = Some(sender);
            }
            self.call("process.start", json!({ "id": remote_id }), false)?;
            Ok(())
        })();
        if let Err(error) = setup {
            let _ignored = self.call("process.terminate", json!({ "id": remote_id }), false);
            cleanup(&tokens);
            return Err(error);
        }
        let handle_id = uuid::Uuid::new_v4().simple().to_string();
        let handle = Arc::new(RemoteHandle {
            remote_id,
            stdin_enabled: matches!(stdin_kind, StdinKind::Stream),
            stdin_sender: Mutex::new(stdin_sender),
            collectors: collector_map,
            pipes: Mutex::new(pipe_map),
            state: Mutex::new(HandleState::default()),
            ready: Condvar::new(),
            tokens: Mutex::new(tokens),
        });
        self.handles
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(handle_id.clone(), Arc::clone(&handle));
        self.spawn_monitor(&handle_id, Arc::clone(&handle));
        Ok(json!({ "handle": handle_id }))
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the monitor mirrors the done/terminate settlement arms and output finalization in one flow"
    )]
    fn spawn_monitor(&self, handle_id: &str, handle: Arc<RemoteHandle>) {
        let requester = Arc::clone(&self.requester);
        let remote_id = handle.remote_id.clone();
        let _ignored = std::thread::Builder::new()
            .name(format!("fr-subprocess-ssh-monitor-{handle_id}"))
            .spawn(move || {
                let done_result = requester(
                    "process.done",
                    json!({ "id": remote_id }),
                    true,
                )
                .and_then(|value| {
                    serde_json::from_value::<Done>(value)
                        .map_err(|error| RpcError::new(format!("done decode failed: {error}")))
                });
                match done_result {
                    Ok(done) => {
                        let mut failure: Option<RpcError> = None;
                        for (name, snapshot) in [
                            ("stdout", done.collected.stdout.as_ref()),
                            ("stderr", done.collected.stderr.as_ref()),
                        ] {
                            let spill = if name == "stdout" {
                                done.spills.stdout.clone()
                            } else {
                                done.spills.stderr.clone()
                            };
                            match (handle.collectors.get(name), snapshot) {
                                (Some(collector), Some(snapshot)) => {
                                    if let Err(error) =
                                        collector.update(snapshot, true, spill)
                                    {
                                        failure.get_or_insert(error);
                                    }
                                }
                                (Some(_), None) | (None, Some(_)) => {
                                    failure.get_or_insert_with(|| {
                                        RpcError::new(
                                            "SSH helper returned mismatched output collection modes",
                                        )
                                    });
                                }
                                (None, None) => {}
                            }
                        }
                        if let Some(error) = failure {
                            let _ignored = requester(
                                "process.terminate",
                                json!({ "id": remote_id }),
                                false,
                            );
                            let mut state = handle
                                .state
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner);
                            state.error = Some(error);
                            state.settled = true;
                            state.quiescent = true;
                            drop(state);
                            handle.ready.notify_all();
                            return;
                        }
                        let outcome = Outcome {
                            exit_code: done.outcome.exit_code,
                            signal: done.outcome.signal,
                        };
                        {
                            let mut state = handle
                                .state
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner);
                            state.outcome = Some(outcome);
                            state.settled = true;
                            drop(state);
                            handle.ready.notify_all();
                        }
                        let quiescent = requester(
                            "process.wait",
                            json!({ "id": remote_id }),
                            true,
                        );
                        let mut state = handle
                            .state
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner);
                        match quiescent {
                            Ok(_) => state.quiescent = true,
                            Err(error) => {
                                if state.error.is_none() {
                                    state.error = Some(error);
                                }
                                state.quiescent = true;
                            }
                        }
                        drop(state);
                        handle.ready.notify_all();
                    }
                    Err(error) => {
                        let _ignored = requester(
                            "process.terminate",
                            json!({ "id": remote_id }),
                            false,
                        );
                        let mut state = handle
                            .state
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner);
                        state.error = Some(error);
                        state.settled = true;
                        state.quiescent = true;
                        drop(state);
                        handle.ready.notify_all();
                        close_stdin_stream(&handle.stdin_sender);
                    }
                }
            });
    }

    fn handle(&self, request: &Value) -> Result<Arc<RemoteHandle>, RpcError> {
        let handle = request
            .get("handle")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("request requires handle"))?;
        self.handles
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(handle)
            .cloned()
            .ok_or_else(|| RpcError::new(format!("unknown subprocess handle {handle}")))
    }

    fn read(&self, request: &Value) -> Result<Value, RpcError> {
        let handle = self.handle(request)?;
        let stream = request
            .get("stream")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("read requires stream"))?;
        let from = request.get("from").and_then(Value::as_u64).unwrap_or(0);
        let collector = handle
            .collectors
            .get(stream)
            .ok_or_else(|| RpcError::new(format!("handle has no collected {stream} stream")))?;
        let value = if request.get("raw").and_then(Value::as_bool) == Some(true) {
            let (read, (tail, base)) = collector.read_with_raw(from);
            let mut value = serde_json::to_value(read)
                .map_err(|error| RpcError::new(format!("read encode failed: {error}")))?;
            value["tail_base64"] = json!(encode_base64(&tail));
            value["tail_base"] = json!(base);
            value
        } else {
            serde_json::to_value(collector.read_from(from))
                .map_err(|error| RpcError::new(format!("read encode failed: {error}")))?
        };
        Ok(value)
    }

    fn wait(&self, request: &Value) -> Result<Value, RpcError> {
        let handle = self.handle(request)?;
        let timeout_ms = request
            .get("timeout_ms")
            .and_then(Value::as_f64)
            .ok_or_else(|| RpcError::new("wait requires timeout_ms"))?;
        let timeout_ms = wait_milliseconds(timeout_ms, "wait timeout_ms")?;
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let mut state = handle.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(error) = &state.error {
                return Err(error.clone());
            }
            if state.quiescent {
                if let Some(outcome) = &state.outcome {
                    let mut message = json!({ "settled": true });
                    if let Some(exit_code) = outcome.exit_code {
                        message["exit_code"] = json!(exit_code);
                    }
                    if let Some(signal) = &outcome.signal {
                        message["signal"] = json!(signal);
                    }
                    if let Some(reason) = &state.kill_reason {
                        message["kill_reason"] = json!(reason);
                    }
                    return Ok(message);
                }
                return Ok(json!({ "settled": false }));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(json!({ "settled": false }));
            }
            let (next, _timeout) = handle
                .ready
                .wait_timeout(state, remaining)
                .unwrap_or_else(PoisonError::into_inner);
            state = next;
        }
    }

    fn terminate(&self, request: &Value) -> Result<Value, RpcError> {
        let handle = self.handle(request)?;
        if let Some(reason) = request.get("reason").and_then(Value::as_str) {
            let mut state = handle.state.lock().unwrap_or_else(PoisonError::into_inner);
            if state.kill_reason.is_none() {
                state.kill_reason = Some(reason.to_owned());
            }
        }
        {
            let state = handle.state.lock().unwrap_or_else(PoisonError::into_inner);
            if state.quiescent && (state.outcome.is_some() || state.error.is_some()) {
                return Ok(json!({}));
            }
        }
        self.call("process.terminate", json!({ "id": handle.remote_id }), true)?;
        {
            let mut state = handle.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.quiescent = true;
            drop(state);
            handle.ready.notify_all();
        }
        close_stdin_stream(&handle.stdin_sender);
        Ok(json!({}))
    }

    fn resolve_executable(&self, request: &Value) -> Result<Value, RpcError> {
        let command = request
            .get("command")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("resolveExecutable requires command"))?;
        let mut params = json!({ "command": command });
        if let Some(env) = request.get("env").filter(|value| !value.is_null()) {
            params["env"] = env.clone();
        }
        let reply = self.call("executable", params, false)?;
        let path = reply
            .as_str()
            .ok_or_else(|| RpcError::new("executable reply must be a string"))?;
        Ok(json!({ "path": path }))
    }

    fn write_stdin(&self, request: &Value, close: bool) -> Result<Value, RpcError> {
        let handle = self.handle(request)?;
        if close {
            close_stdin_stream(&handle.stdin_sender);
            return Ok(json!({}));
        }
        let data = request
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("write requires string data"))?;
        if !handle.stdin_enabled {
            return Err(RpcError::new("subprocess handle has no streamed stdin"));
        }
        let sender = handle
            .stdin_sender
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| RpcError::new("subprocess stdin stream is closed"))?;
        sender
            .send(StdinCommand::Write(data.as_bytes().to_vec()))
            .map_err(|_error| RpcError::new("subprocess stdin stream is closed"))?;
        Ok(json!({}))
    }

    fn wait_output(&self, request: &Value) -> Result<Value, RpcError> {
        let handle = self.handle(request)?;
        let stream = request
            .get("stream")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("waitOutput requires stream"))?;
        let from = request.get("from").and_then(Value::as_u64).unwrap_or(0);
        let wait_from = request
            .get("wait_from")
            .and_then(Value::as_u64)
            .unwrap_or(from);
        let max_bytes = match request.get("max_bytes") {
            None | Some(Value::Null) => usize::MAX,
            Some(value) => {
                let raw = value.as_u64().filter(|raw| *raw > 0).ok_or_else(|| {
                    RpcError::new("waitOutput max_bytes must be a positive integer")
                })?;
                usize::try_from(raw).unwrap_or(usize::MAX)
            }
        };
        let timeout_ms = request
            .get("timeout_ms")
            .and_then(Value::as_f64)
            .ok_or_else(|| RpcError::new("waitOutput requires timeout_ms"))?;
        let timeout_ms = wait_milliseconds(timeout_ms, "waitOutput timeout_ms")?;
        let collector = handle
            .collectors
            .get(stream)
            .ok_or_else(|| RpcError::new(format!("handle has no collected {stream} stream")))?;
        let (read, sealed) = collector.wait_for_growth_bounded(
            from,
            wait_from,
            max_bytes,
            Duration::from_millis(timeout_ms),
        );
        let read = serde_json::to_value(read)
            .map_err(|error| RpcError::new(format!("read encode failed: {error}")))?;
        Ok(json!({ "read": read, "sealed": sealed }))
    }

    fn read_stream(&self, request: &Value) -> Result<Value, RpcError> {
        let handle = self.handle(request)?;
        let stream = request
            .get("stream")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("readStream requires stream"))?;
        let timeout_ms = request
            .get("timeout_ms")
            .and_then(Value::as_f64)
            .ok_or_else(|| RpcError::new("readStream requires timeout_ms"))?;
        let timeout_ms = wait_milliseconds(timeout_ms, "readStream timeout_ms")?;
        let channel = handle
            .pipes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(stream)
            .cloned()
            .ok_or_else(|| RpcError::new(format!("handle has no streamed {stream} stream")))?;
        let chunk = channel.read_chunk(Duration::from_millis(timeout_ms));
        Ok(json!({
            "data": encode_base64(&chunk.data),
            "eof": chunk.eof,
        }))
    }

    fn dispose(&self, request: &Value) -> Result<Value, RpcError> {
        let handle_id = request
            .get("handle")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("dispose requires handle"))?;
        let removed = self
            .handles
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(handle_id);
        let mut tokens = Vec::new();
        if let Some(handle) = removed {
            for channel in handle
                .pipes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .values()
            {
                channel.close();
            }
            let settled = {
                let state = handle.state.lock().unwrap_or_else(PoisonError::into_inner);
                state.quiescent && (state.outcome.is_some() || state.error.is_some())
            };
            if !settled {
                let _ignored = self.call(
                    "process.terminate",
                    json!({ "id": handle.remote_id }),
                    false,
                );
            }
            tokens.extend(
                handle
                    .tokens
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .drain(..),
            );
        }
        let terminal = self
            .terminals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(handle_id);
        if let Some(record) = terminal {
            let settled = {
                let state = record.state.lock().unwrap_or_else(PoisonError::into_inner);
                state.quiescent && (state.outcome.is_some() || state.error.is_some())
            };
            if !settled {
                let _ignored = self.call(
                    "process.terminate",
                    json!({ "id": record.remote_id }),
                    false,
                );
            }
            tokens.extend(
                record
                    .tokens
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .drain(..),
            );
        }
        for token in tokens {
            (self.release_stream)(&token);
        }
        Ok(json!({}))
    }

    fn host_exit(&self) -> Value {
        let mut remote_ids: Vec<String> = self
            .handles
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .map(|handle| handle.remote_id.clone())
            .collect();
        remote_ids.extend(
            self.terminals
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .values()
                .map(|record| record.remote_id.clone()),
        );
        for remote_id in remote_ids {
            let _ignored = self.call("process.terminate", json!({ "id": remote_id }), false);
        }
        json!({})
    }

    fn terminal_environment(&self) -> Result<Value, RpcError> {
        let reply = self.call("terminal.environment", json!({}), false)?;
        let platform = reply
            .get("platform")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("terminal environment requires platform"))?;
        if !matches!(platform, "posix" | "windows") {
            return Err(RpcError::new("terminal environment platform is invalid"));
        }
        Ok(json!({
            "platform": platform,
            "defaultShell": reply.get("defaultShell").cloned().filter(|v| !v.is_null()),
        }))
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the terminal spawn arm mirrors the prepare/connect/start/wait sequence one step per line"
    )]
    fn terminal_spawn(&self, request: &Value) -> Result<Value, RpcError> {
        let argv: Vec<String> = request
            .get("argv")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| RpcError::new(format!("terminal argv: {error}")))?
            .ok_or_else(|| RpcError::new("terminalSpawn requires argv"))?;
        let cwd = request
            .get("cwd")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("terminalSpawn requires cwd"))?
            .to_owned();
        let terminal_type = request
            .get("terminal_type")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("terminalSpawn requires terminal_type"))?
            .to_owned();
        let rows = request
            .get("rows")
            .and_then(Value::as_u64)
            .ok_or_else(|| RpcError::new("terminalSpawn requires rows"))?;
        let cols = request
            .get("cols")
            .and_then(Value::as_u64)
            .ok_or_else(|| RpcError::new("terminalSpawn requires cols"))?;
        let grace_ms = request
            .get("grace_ms")
            .and_then(Value::as_f64)
            .ok_or_else(|| RpcError::new("terminalSpawn requires grace_ms"))?;
        let grace_ms = milliseconds_u64(grace_ms, "terminalSpawn grace_ms")?;
        let env: Option<BTreeMap<String, Option<String>>> = match request.get("env") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                serde_json::from_value(value.clone())
                    .map_err(|error| RpcError::new(format!("terminal env: {error}")))?,
            ),
        };
        let shell_activity = request.get("shell_activity").and_then(Value::as_bool);
        let spawn_request = SpawnRequest {
            argv,
            cwd,
            env,
            grace_ms,
            stdio: None,
            terminal: Some(TerminalRequest {
                terminal_type,
                rows,
                cols,
                shell_activity,
            }),
        };
        let payload = serde_json::to_value(&spawn_request)
            .map_err(|error| RpcError::new(format!("terminal request encode failed: {error}")))?;
        let prepared: Prepared =
            serde_json::from_value(self.call("process.prepare", payload, false)?)
                .map_err(|error| RpcError::new(format!("prepared terminal: {error}")))?;
        let remote_id = prepared.id.clone();
        let Some(endpoint) = prepared.streams.get("terminal") else {
            let _ignored = self.call("process.terminate", json!({ "id": remote_id }), false);
            return Err(RpcError::new(
                "prepared terminal omitted the terminal stream",
            ));
        };
        let (secure, token) = match connect_endpoint(
            endpoint,
            &self.prepare_stream,
            &self.release_stream,
            self.timeout_ms,
        ) {
            Ok(pair) => pair,
            Err(error) => {
                let _ignored = self.call("process.terminate", json!({ "id": remote_id }), false);
                return Err(error);
            }
        };
        let tokens = vec![token];
        let (mut reader, _writer) = secure.split();
        let record = Arc::new(TerminalRecord {
            remote_id: remote_id.clone(),
            output: Mutex::new(TerminalOutput::default()),
            state: Mutex::new(HandleState::default()),
            ready: Condvar::new(),
            tokens: Mutex::new(tokens),
        });
        let output_record = Arc::clone(&record);
        let _ignored = std::thread::Builder::new()
            .name("fr-subprocess-ssh-terminal-out".to_owned())
            .spawn(move || pump_terminal_output(&mut reader, &output_record));
        let started = match self.call("process.start", json!({ "id": remote_id }), false) {
            Ok(value) => value,
            Err(error) => {
                let _ignored = self.call("process.terminate", json!({ "id": remote_id }), false);
                for token in record
                    .tokens
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .drain(..)
                {
                    (self.release_stream)(&token);
                }
                return Err(error);
            }
        };
        let pid = started.get("pid").and_then(Value::as_u64).unwrap_or(0);
        let handle_id = uuid::Uuid::new_v4().simple().to_string();
        self.terminals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(handle_id.clone(), Arc::clone(&record));
        let requester = Arc::clone(&self.requester);
        let wait_id = remote_id;
        let _ignored = std::thread::Builder::new()
            .name(format!("fr-subprocess-ssh-terminal-wait-{handle_id}"))
            .spawn(move || {
                let result =
                    requester("process.done", json!({ "id": wait_id }), true).and_then(|value| {
                        serde_json::from_value::<Done>(value)
                            .map_err(|error| RpcError::new(format!("done decode failed: {error}")))
                    });
                let mut state = record.state.lock().unwrap_or_else(PoisonError::into_inner);
                match result {
                    Ok(done) => {
                        state.outcome = Some(Outcome {
                            exit_code: done.outcome.exit_code,
                            signal: done.outcome.signal,
                        });
                        state.settled = true;
                        state.quiescent = true;
                    }
                    Err(error) => {
                        state.error = Some(error);
                        state.settled = true;
                        state.quiescent = true;
                    }
                }
                drop(state);
                record.ready.notify_all();
            });
        Ok(json!({ "handle": handle_id, "pid": pid }))
    }

    fn terminal_record(&self, request: &Value) -> Result<Arc<TerminalRecord>, RpcError> {
        let handle = request
            .get("handle")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("request requires handle"))?;
        self.terminals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(handle)
            .cloned()
            .ok_or_else(|| RpcError::new(format!("unknown terminal handle {handle}")))
    }

    fn terminal_request(&self, request: &Value, operation: &str) -> Result<Value, RpcError> {
        let record = self.terminal_record(request)?;
        let mut params = json!({ "id": record.remote_id });
        match operation {
            "write" => {
                params["value"] = request
                    .get("data")
                    .or_else(|| request.get("value"))
                    .cloned()
                    .ok_or_else(|| RpcError::new("terminal write requires data"))?;
            }
            "signal" => {
                params["value"] = request
                    .get("signal")
                    .or_else(|| request.get("value"))
                    .cloned()
                    .ok_or_else(|| RpcError::new("terminal signal requires signal"))?;
            }
            "inspect" | "activity" => {}
            other => return Err(RpcError::new(format!("unknown terminal operation {other}"))),
        }
        self.call(&format!("terminal.{operation}"), params, false)
    }

    fn terminal_resize(&self, request: &Value) -> Result<Value, RpcError> {
        let record = self.terminal_record(request)?;
        let cols = request
            .get("cols")
            .and_then(Value::as_u64)
            .ok_or_else(|| RpcError::new("terminalResize requires cols"))?;
        let rows = request
            .get("rows")
            .and_then(Value::as_u64)
            .ok_or_else(|| RpcError::new("terminalResize requires rows"))?;
        let _ = self.call(
            "terminal.resize",
            json!({ "id": record.remote_id, "cols": cols, "rows": rows }),
            false,
        )?;
        Ok(json!({}))
    }

    fn terminal_terminate(&self, request: &Value) -> Result<Value, RpcError> {
        let record = self.terminal_record(request)?;
        let _ = self.call("process.terminate", json!({ "id": record.remote_id }), true)?;
        for token in record
            .tokens
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain(..)
        {
            (self.release_stream)(&token);
        }
        let mut state = record.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.quiescent = true;
        drop(state);
        record.ready.notify_all();
        Ok(json!({}))
    }

    fn terminal_done(&self, request: &Value) -> Result<Value, RpcError> {
        let record = self.terminal_record(request)?;
        let timeout_ms = wait_milliseconds(
            request
                .get("timeout_ms")
                .and_then(Value::as_f64)
                .unwrap_or(30_000.0),
            "terminalDone timeout_ms",
        )?;
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let mut state = record.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(error) = &state.error {
                return Err(error.clone());
            }
            if let Some(outcome) = &state.outcome
                && state.output_done
            {
                let mut value = json!({ "settled": true });
                if let Some(code) = outcome.exit_code {
                    value["exit_code"] = json!(code);
                }
                if let Some(signal) = &outcome.signal {
                    value["signal"] = json!(signal);
                }
                return Ok(value);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(json!({ "settled": false }));
            }
            let (next, _wait) = record
                .ready
                .wait_timeout(state, remaining)
                .unwrap_or_else(PoisonError::into_inner);
            state = next;
        }
    }

    fn terminal_read(&self, request: &Value) -> Result<Value, RpcError> {
        let record = self.terminal_record(request)?;
        let from = request.get("from").and_then(Value::as_u64).unwrap_or(0);
        let finalized = {
            let state = record.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.output_done || state.error.is_some()
        };
        let output = record.output.lock().unwrap_or_else(PoisonError::into_inner);
        let total = output.total;
        let base = total.saturating_sub(output.bytes.len() as u64);
        let lossy = from < base;
        let start = if lossy {
            0
        } else {
            usize::try_from(from - base)
                .unwrap_or(usize::MAX)
                .min(output.bytes.len())
        };
        let slice = &output.bytes[start..];
        // Hold back a trailing incomplete UTF-8 sequence until the next byte
        // arrives (or the terminal settles) so a multibyte character split
        // across reads is not permanently replaced with U+FFFD.
        let (text, consumed) = match std::str::from_utf8(slice) {
            Ok(text) => (text.to_owned(), slice.len()),
            Err(error) if error.error_len().is_none() && !finalized => {
                let valid = error.valid_up_to();
                (String::from_utf8_lossy(&slice[..valid]).into_owned(), valid)
            }
            Err(_) => (String::from_utf8_lossy(slice).into_owned(), slice.len()),
        };
        let next_offset = total - (slice.len() - consumed) as u64;
        drop(output);
        Ok(json!({
            "text": text,
            "next_offset": next_offset,
            "lossy": lossy,
        }))
    }
}

fn close_stdin_stream(slot: &Mutex<Option<SyncSender<StdinCommand>>>) {
    let sender = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(sender) = sender {
        let _ignored = sender.try_send(StdinCommand::Close);
    }
}

fn stdin_pump(receiver: &std::sync::mpsc::Receiver<StdinCommand>, writer: &mut SecureWriter) {
    while let Ok(command) = receiver.recv() {
        match command {
            StdinCommand::Write(bytes) => {
                if writer.write_all(&bytes).is_err() {
                    break;
                }
            }
            StdinCommand::Close => break,
        }
    }
    let _ignored = writer.flush();
    let _ignored = writer.shutdown();
}

fn pump_terminal_output(reader: &mut SecureReader, record: &Arc<TerminalRecord>) {
    let mut buffer = vec![0_u8; 65_536];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(count) => {
                let mut output = record.output.lock().unwrap_or_else(PoisonError::into_inner);
                output.total = output.total.saturating_add(count as u64);
                output.bytes.extend_from_slice(&buffer[..count]);
                if output.bytes.len() > MAX_TERMINAL_RETAIN {
                    let excess = output.bytes.len() - MAX_TERMINAL_RETAIN;
                    output.bytes.drain(..excess);
                }
            }
        }
    }
    let mut state = record.state.lock().unwrap_or_else(PoisonError::into_inner);
    state.output_done = true;
    drop(state);
    record.ready.notify_all();
}
