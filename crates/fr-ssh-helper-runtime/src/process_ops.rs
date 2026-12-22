// Rust guideline compliant 2026-12-19
//! Helper-side process ownership (dsh `helper-processes.ts` behavioral
//! port).
//!
//! It covers prepared stream reservations, ordinary managed ranges,
//! terminals, collected-output snapshots, cancellation and lease-close
//! cleanup.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use fr_shell::inspect::ProcFs;
use fr_shell::subprocess::{
    self, OutputCollector, OutputMode, SpawnSpec, SpillCap, StdinMode, Stdio, SubprocessHandle,
};
use fr_shell::terminal::{TerminalHandle, TerminalSpawnSpec, spawn_terminal};
use fr_ssh::RpcPeer;
use fr_ssh::protocol::{CancelToken, RpcError, SSH_MAX_PROCESS_HANDLES};
use fr_ssh::schemas::output_snapshot_frame_limit;
use fr_ssh::schemas::{
    Collection, Done, Foreground, Outcome, OutputSnapshot, SpawnRequest, StreamEndpoint,
    TerminalActivity, TerminalRequest,
};
use fr_ssh::security::{SecureStream, server_handshake};
use fr_wire::base64::encode_base64;
use serde_json::{Value, json};

use crate::fs_ops::HelperFs;

/// Completion slots preserve the original rejection for late `done`
/// requests even after the active record is released.
struct DoneSlot {
    state: Mutex<Option<Result<Done, RpcError>>>,
    ready: Condvar,
}

impl std::fmt::Debug for DoneSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DoneSlot").finish_non_exhaustive()
    }
}

impl DoneSlot {
    const fn new() -> Self {
        Self {
            state: Mutex::new(None),
            ready: Condvar::new(),
        }
    }

    fn publish(&self, result: Result<Done, RpcError>) {
        let mut slot = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.is_none() {
            *slot = Some(result);
        }
        drop(slot);
        self.ready.notify_all();
    }

    fn wait(&self, token: &CancelToken) -> Result<Done, RpcError> {
        let mut slot = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(result) = slot.as_ref() {
                return result.clone();
            }
            if token.is_aborted() {
                return Err(RpcError::new(
                    token
                        .reason()
                        .unwrap_or_else(|| "SSH operation cancelled".to_owned()),
                ));
            }
            let (next, _timeout) = self
                .ready
                .wait_timeout(slot, Duration::from_millis(10))
                .unwrap_or_else(PoisonError::into_inner);
            slot = next;
        }
    }
}

#[derive(Debug)]
struct EndpointState {
    live: Option<SecureStream>,
    stopped: bool,
}

struct Endpoint {
    path: PathBuf,
    capability: [u8; 32],
    state: Arc<(Mutex<EndpointState>, Condvar)>,
    stop: Arc<AtomicBool>,
    accept_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl std::fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Endpoint")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl Endpoint {
    fn open(path: PathBuf, capability: [u8; 32], timeout: Duration) -> Result<Self, RpcError> {
        let listener = UnixListener::bind(&path)
            .map_err(|error| RpcError::new(format!("SSH stream listener failed: {error}")))?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .map_err(|error| RpcError::new(format!("SSH stream chmod failed: {error}")))?;
        listener
            .set_nonblocking(true)
            .map_err(|error| RpcError::new(format!("SSH stream listener failed: {error}")))?;
        let state = Arc::new((
            Mutex::new(EndpointState {
                live: None,
                stopped: false,
            }),
            Condvar::new(),
        ));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_state = Arc::clone(&state);
        let thread_stop = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name("fr-ssh-stream-accept".to_owned())
            .spawn(move || {
                loop {
                    if thread_stop.load(Ordering::SeqCst) {
                        break;
                    }
                    match listener.accept() {
                        Ok((stream, _address)) => {
                            let _ignored = stream.set_nonblocking(false);
                            match server_handshake(&stream, &capability, timeout) {
                                Ok(secure) => {
                                    let mut guard = thread_state
                                        .0
                                        .lock()
                                        .unwrap_or_else(PoisonError::into_inner);
                                    if guard.stopped || guard.live.is_some() {
                                        drop(secure);
                                    } else {
                                        guard.live = Some(secure);
                                        drop(guard);
                                        thread_state.1.notify_all();
                                        thread_stop.store(true, Ordering::SeqCst);
                                        break;
                                    }
                                }
                                Err(_error) => {
                                    // Reject an unauthenticated/stalled peer;
                                    // the legitimate client still connects.
                                }
                            }
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            let _outcome =
                                fr_timeout::WaitToken::new().wait_for(Duration::from_millis(5));
                        }
                        Err(_error) => {
                            if thread_stop.load(Ordering::SeqCst) {
                                break;
                            }
                            let _outcome =
                                fr_timeout::WaitToken::new().wait_for(Duration::from_millis(5));
                        }
                    }
                }
            })
            .map_err(|error| RpcError::new(format!("SSH listener thread spawn failed: {error}")))?;
        Ok(Self {
            path,
            capability,
            state,
            stop,
            accept_thread: Mutex::new(Some(handle)),
        })
    }

    fn capability_hex(&self) -> String {
        hex32(&self.capability)
    }

    fn wait_connected(
        &self,
        token: &CancelToken,
        controller: &CancelToken,
    ) -> Result<SecureStream, RpcError> {
        let mut guard = self.state.0.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(stream) = guard.live.take() {
                return Ok(stream);
            }
            if guard.stopped {
                return Err(RpcError::new("SSH stream reservation closed"));
            }
            if token.is_aborted() {
                return Err(RpcError::new(
                    token
                        .reason()
                        .unwrap_or_else(|| "SSH operation cancelled".to_owned()),
                ));
            }
            if controller.is_aborted() {
                return Err(RpcError::new(
                    controller
                        .reason()
                        .unwrap_or_else(|| "SSH process termination requested".to_owned()),
                ));
            }
            let (next, _timeout) = self
                .state
                .1
                .wait_timeout(guard, Duration::from_millis(10))
                .unwrap_or_else(PoisonError::into_inner);
            guard = next;
        }
    }

    fn close(&self) {
        self.stop.store(true, Ordering::SeqCst);
        {
            let mut guard = self.state.0.lock().unwrap_or_else(PoisonError::into_inner);
            guard.stopped = true;
            guard.live = None;
            drop(guard);
            self.state.1.notify_all();
        }
        let accept_thread = self
            .accept_thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(handle) = accept_thread {
            let _ignored = handle.join();
        }
        let _ignored = std::fs::remove_file(&self.path);
    }
}

struct ChildCapture {
    collector: Arc<OutputCollector>,
    stop: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    join: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl std::fmt::Debug for ChildCapture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChildCapture").finish_non_exhaustive()
    }
}

struct ProcessRecord {
    request: SpawnRequest,
    directory: PathBuf,
    endpoints: Mutex<HashMap<String, Arc<Endpoint>>>,
    controller: CancelToken,
    expiry_stop: Arc<(Mutex<bool>, Condvar)>,
    start_requested: AtomicBool,
    ordinary: Mutex<Option<Arc<SubprocessHandle>>>,
    terminal: Mutex<Option<Arc<TerminalHandle>>>,
    captures: Mutex<HashMap<&'static str, Arc<ChildCapture>>>,
    output_threads: Mutex<Vec<std::thread::JoinHandle<()>>>,
    done_slot: Arc<DoneSlot>,
    released: AtomicBool,
}

impl std::fmt::Debug for ProcessRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessRecord")
            .field("directory", &self.directory)
            .finish_non_exhaustive()
    }
}

impl ProcessRecord {
    fn new(request: SpawnRequest, directory: PathBuf) -> Self {
        Self {
            request,
            directory,
            endpoints: Mutex::new(HashMap::new()),
            controller: CancelToken::new(),
            expiry_stop: Arc::new((Mutex::new(false), Condvar::new())),
            start_requested: AtomicBool::new(false),
            ordinary: Mutex::new(None),
            terminal: Mutex::new(None),
            captures: Mutex::new(HashMap::new()),
            output_threads: Mutex::new(Vec::new()),
            done_slot: Arc::new(DoneSlot::new()),
            released: AtomicBool::new(false),
        }
    }
}

type CompletedTable = (HashMap<String, Arc<DoneSlot>>, VecDeque<String>);

enum HandleLookup {
    Active(Arc<ProcessRecord>),
    Completed(Arc<DoneSlot>),
}

/// The helper's process manager.
pub struct RemoteProcesses {
    root: PathBuf,
    fs: Arc<HelperFs>,
    records: Mutex<HashMap<String, Arc<ProcessRecord>>>,
    completed: Mutex<CompletedTable>,
    closing: AtomicBool,
    limit: usize,
    preparation_ms: u64,
}

impl std::fmt::Debug for RemoteProcesses {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteProcesses")
            .field("root", &self.root)
            .field("limit", &self.limit)
            .finish_non_exhaustive()
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "the millisecond grace is bounded below the i32 timer ceiling and exactly representable in f64"
)]
const fn millis_f64(value: u64) -> f64 {
    value as f64
}

fn hex32(bytes: &[u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn random_capability() -> Result<[u8; 32], RpcError> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| RpcError::new(format!("entropy: {error}")))?;
    Ok(bytes)
}

impl RemoteProcesses {
    /// Creates the manager over the helper root and filesystem world.
    ///
    /// # Errors
    ///
    /// Returns root-directory creation failures.
    pub fn new(root: PathBuf, fs: Arc<HelperFs>) -> Result<Arc<Self>, String> {
        std::fs::create_dir_all(&root).map_err(|error| format!("SSH root failed: {error}"))?;
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("SSH root chmod failed: {error}"))?;
        Ok(Arc::new(Self {
            root,
            fs,
            records: Mutex::new(HashMap::new()),
            completed: Mutex::new((HashMap::new(), VecDeque::new())),
            closing: AtomicBool::new(false),
            limit: SSH_MAX_PROCESS_HANDLES,
            preparation_ms: 30_000,
        }))
    }

    /// Allocates private stream listeners and returns the reservation
    /// coordinates (no target executes until `start`).
    ///
    /// # Errors
    ///
    /// Returns capacity, request-shape or listener-allocation failures.
    pub fn prepare(self: &Arc<Self>, raw: Value) -> Result<Value, RpcError> {
        if self.closing.load(Ordering::SeqCst) {
            return Err(RpcError::new("SSH process capacity unavailable"));
        }
        let request: SpawnRequest = serde_json::from_value(raw)
            .map_err(|error| RpcError::new(format!("spawn request: {error}")))?;
        request.validate().map_err(RpcError::new)?;
        let id = uuid::Uuid::new_v4().to_string();
        let directory = self.root.join(&id);
        let record = Arc::new(ProcessRecord::new(request.clone(), directory.clone()));
        {
            let mut records = self.records.lock().unwrap_or_else(PoisonError::into_inner);
            if records.len() >= self.limit {
                return Err(RpcError::new("SSH process capacity unavailable"));
            }
            records.insert(id.clone(), Arc::clone(&record));
        }
        let names: Vec<&'static str> = if request.terminal.is_some() {
            vec!["terminal"]
        } else {
            let mut names = vec!["stdout", "stderr"];
            if let Some(stdio) = &request.stdio {
                if stdio.stdin.as_str() == Some("pipe") {
                    names.push("stdin");
                }
                if stdio.control.as_deref() == Some("pipe") {
                    names.push("control");
                }
            }
            names
        };
        let setup = (|| -> Result<BTreeMap<String, StreamEndpoint>, RpcError> {
            std::fs::create_dir_all(&directory)
                .map_err(|error| RpcError::new(format!("SSH process directory failed: {error}")))?;
            std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))
                .map_err(|error| RpcError::new(format!("SSH process chmod failed: {error}")))?;
            let mut streams = BTreeMap::new();
            for name in names {
                let capability = random_capability()?;
                let path = directory.join(name);
                let endpoint = Arc::new(Endpoint::open(
                    path.clone(),
                    capability,
                    Duration::from_millis(self.preparation_ms),
                )?);
                streams.insert(
                    name.to_owned(),
                    StreamEndpoint {
                        path: path.to_string_lossy().into_owned(),
                        capability: endpoint.capability_hex(),
                    },
                );
                record
                    .endpoints
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(name.to_owned(), endpoint);
            }
            Ok(streams)
        })();
        let streams = match setup {
            Ok(streams) => streams,
            Err(error) => {
                let _ignored = self.release(&id);
                return Err(error);
            }
        };
        self.spawn_expiry(&id, &record);
        let prepared = fr_ssh::schemas::Prepared {
            id,
            streams: streams.into_iter().collect(),
        };
        serde_json::to_value(prepared)
            .map_err(|error| RpcError::new(format!("prepared encode failed: {error}")))
    }

    #[expect(
        clippy::significant_drop_tightening,
        reason = "the stop guard is held only across the timed condvar wait and dropped before release"
    )]
    fn spawn_expiry(self: &Arc<Self>, id: &str, record: &Arc<ProcessRecord>) {
        let stop = Arc::clone(&record.expiry_stop);
        let wait = Duration::from_millis(self.preparation_ms);
        let manager = Arc::clone(self);
        let timer_id = id.to_owned();
        let _ignored = std::thread::Builder::new()
            .name(format!("fr-ssh-helper-expiry-{timer_id}"))
            .spawn(move || {
                let (flag, cond) = &*stop;
                let expired = {
                    let guard = flag.lock().unwrap_or_else(PoisonError::into_inner);
                    if *guard {
                        drop(guard);
                        false
                    } else {
                        let (mut guard, _) = cond
                            .wait_timeout(guard, wait)
                            .unwrap_or_else(PoisonError::into_inner);
                        if *guard {
                            drop(guard);
                            false
                        } else {
                            *guard = true;
                            drop(guard);
                            true
                        }
                    }
                };
                if !expired {
                    return;
                }
                if let Some(record) = manager.take_unstarted(&timer_id) {
                    let _ignored = Self::release_record(&record);
                }
            });
    }

    /// Starts the reserved process once all data channels are authenticated.
    ///
    /// # Errors
    ///
    /// Returns duplicate-start, capacity/closing, stream, spawn or
    /// termination failures.
    pub fn start(self: &Arc<Self>, id: &str, token: &CancelToken) -> Result<Value, RpcError> {
        let record = {
            let records = self.records.lock().unwrap_or_else(PoisonError::into_inner);
            let record = records
                .get(id)
                .cloned()
                .ok_or_else(|| RpcError::new("Unknown or expired SSH process handle"))?;
            let already_requested = record.start_requested.swap(true, Ordering::SeqCst);
            drop(records);
            if already_requested {
                return Err(RpcError::new("SSH process launch was already requested"));
            }
            record
        };
        if self.closing.load(Ordering::SeqCst) {
            return Err(RpcError::new("SSH helper is closing"));
        }
        token.check().map_err(RpcError::new)?;
        {
            let (stop, cond) = &*record.expiry_stop;
            *stop.lock().unwrap_or_else(PoisonError::into_inner) = true;
            cond.notify_all();
        }
        let result = self.start_once(id, &record, token);
        if let Err(error) = &result {
            record.done_slot.publish(Err(error.clone()));
            self.finish_failed(id, &record);
        }
        result
    }

    fn start_once(
        self: &Arc<Self>,
        id: &str,
        record: &Arc<ProcessRecord>,
        token: &CancelToken,
    ) -> Result<Value, RpcError> {
        let endpoints: HashMap<String, Arc<Endpoint>> = record
            .endpoints
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let mut streams: HashMap<String, SecureStream> = HashMap::new();
        for (name, endpoint) in &endpoints {
            let stream = endpoint.wait_connected(token, &record.controller)?;
            streams.insert(name.clone(), stream);
        }
        token.check().map_err(RpcError::new)?;
        record.controller.check().map_err(RpcError::new)?;
        if self.closing.load(Ordering::SeqCst) {
            return Err(RpcError::new("SSH helper is closing"));
        }
        let request = record.request.clone();
        let cwd = self.fs.resolve_path(&request.cwd, None)?;
        if let Some(terminal) = request.terminal.as_ref() {
            let terminal_stream = streams
                .remove("terminal")
                .ok_or_else(|| RpcError::new("SSH terminal endpoint was not connected"))?;
            let pid =
                self.spawn_terminal_process(id, record, &request, terminal, &cwd, terminal_stream)?;
            return Ok(json!({ "pid": pid }));
        }
        let handle = Self::spawn_ordinary_process(record, &request, &cwd, &mut streams)?;
        self.start_monitor(id.to_owned(), Arc::clone(record), Arc::clone(&handle));
        Ok(json!({}))
    }

    fn spawn_ordinary_process(
        record: &Arc<ProcessRecord>,
        request: &SpawnRequest,
        cwd: &str,
        streams: &mut HashMap<String, SecureStream>,
    ) -> Result<Arc<SubprocessHandle>, RpcError> {
        let stdio_spec = request
            .stdio
            .as_ref()
            .ok_or_else(|| RpcError::new("ordinary spawn requires stdio"))?;
        if stdio_spec.control.as_deref() == Some("pipe") {
            // fr-shell's local provider carries no fd 7 control side channel
            // (dsh's `ordinary.control === undefined` refusal).
            return Err(RpcError::new(
                "Remote subprocess provider did not establish fd 7",
            ));
        }
        let stdin_mode = match &stdio_spec.stdin {
            Value::String(word) if word == "pipe" => StdinMode::Stream,
            Value::Object(object) => StdinMode::Data(
                object
                    .get("data")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            ),
            _ => StdinMode::Ignore,
        };
        let spec = SpawnSpec {
            argv: request.argv.clone(),
            cwd: cwd.to_owned(),
            stdio: Stdio {
                stdin: stdin_mode,
                stdout: OutputMode::Pipe,
                stderr: OutputMode::Pipe,
            },
            grace_ms: millis_f64(request.grace_ms),
            env: request.env.as_ref().map(|env| {
                env.iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect()
            }),
        };
        let handle = subprocess::spawn(&spec, None).map_err(RpcError::new)?;
        let handle = Arc::new(handle);
        *record
            .ordinary
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&handle));
        let stdout_pipe = handle.take_stdout_pipe();
        let stderr_pipe = handle.take_stderr_pipe();
        if let Some(pipe) = stdout_pipe {
            Self::wire_output_channel(
                record,
                "stdout",
                pipe,
                stdio_spec.stdout.clone(),
                streams.remove("stdout"),
            )?;
        }
        if let Some(pipe) = stderr_pipe {
            Self::wire_output_channel(
                record,
                "stderr",
                pipe,
                stdio_spec.stderr.clone(),
                streams.remove("stderr"),
            )?;
        }
        if let Some(stdin_stream) = streams.remove("stdin") {
            let (reader, _writer) = stdin_stream.split();
            let handle_writer = Arc::clone(&handle);
            let _ignored = std::thread::Builder::new()
                .name("fr-ssh-helper-stdin".to_owned())
                .spawn(move || {
                    let mut reader = reader;
                    let mut buffer = [0_u8; 8192];
                    loop {
                        match reader.read(&mut buffer) {
                            Ok(0) | Err(_) => break,
                            Ok(count) => {
                                if handle_writer.write_stdin(&buffer[..count]).is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    handle_writer.close_stdin();
                });
        }
        Ok(handle)
    }

    fn wire_output_channel<R: Read + Send + 'static>(
        record: &Arc<ProcessRecord>,
        name: &'static str,
        mut pipe: R,
        mode: Value,
        stream: Option<SecureStream>,
    ) -> Result<(), RpcError> {
        let Some(stream) = stream else {
            return Ok(());
        };
        let (reader, writer) = stream.split();
        let is_collect = mode.is_object();
        if is_collect {
            let collection: Collection = serde_json::from_value(mode)
                .map_err(|error| RpcError::new(format!("stdio.{name}: {error}")))?;
            let spill = collection.spill.as_ref().map(|spill| SpillCap {
                max_bytes: spill.max_bytes,
            });
            let collector = Arc::new(OutputCollector::new(collection.max_bytes, name, spill));
            let stop = Arc::new(AtomicBool::new(false));
            let done = Arc::new(AtomicBool::new(false));
            let capture_collector = Arc::clone(&collector);
            let capture_stop = Arc::clone(&stop);
            let capture_done = Arc::clone(&done);
            let join = std::thread::Builder::new()
                .name(format!("fr-ssh-helper-capture-{name}"))
                .spawn(move || {
                    let mut buffer = vec![0_u8; 65_536];
                    loop {
                        match pipe.read(&mut buffer) {
                            Ok(0) | Err(_) => break,
                            Ok(count) => {
                                if !capture_stop.load(Ordering::SeqCst) {
                                    capture_collector.push(&buffer[..count]);
                                }
                            }
                        }
                    }
                    capture_done.store(true, Ordering::SeqCst);
                })
                .map_err(|error| RpcError::new(format!("capture thread spawn failed: {error}")))?;
            record
                .captures
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(
                    name,
                    Arc::new(ChildCapture {
                        collector,
                        stop,
                        done,
                        join: Mutex::new(Some(join)),
                    }),
                );
            Self::start_snapshot_forwarder(record, name, reader, writer)?;
        } else {
            let mut writer = writer;
            let _ignored = std::thread::Builder::new()
                .name(format!("fr-ssh-helper-pipe-{name}"))
                .spawn(move || {
                    let reader = reader;
                    let _ = reader;
                    let mut buffer = vec![0_u8; 65_536];
                    loop {
                        match pipe.read(&mut buffer) {
                            Ok(0) | Err(_) => break,
                            Ok(count) => {
                                if writer.write_all(&buffer[..count]).is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    let _ignored = writer.flush();
                    let _ignored = writer.shutdown();
                });
        }
        Ok(())
    }

    fn start_snapshot_forwarder(
        record: &Arc<ProcessRecord>,
        name: &'static str,
        reader: fr_ssh::security::SecureReader,
        writer: fr_ssh::security::SecureWriter,
    ) -> Result<(), RpcError> {
        let collector = record
            .captures
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(name)
            .map(|capture| Arc::clone(&capture.collector))
            .ok_or_else(|| RpcError::new("capture collector missing"))?;
        let (max_bytes, _) = (collector.snapshot_bytes(), 0_u64);
        let _ = max_bytes;
        let collection: Collection =
            serde_json::from_value(record.request.stdio.as_ref().map_or(Value::Null, |stdio| {
                if name == "stdout" {
                    stdio.stdout.clone()
                } else {
                    stdio.stderr.clone()
                }
            }))
            .map_err(|error| RpcError::new(format!("stdio.{name}: {error}")))?;
        let frame_limit = output_snapshot_frame_limit(collection.max_bytes);
        let peer = RpcPeer::new(Box::new(reader), Box::new(writer), frame_limit, 1, None);
        let done = Arc::clone(&record.done_slot);
        let stop = Arc::new(AtomicBool::new(false));
        let collector_clone = Arc::clone(&collector);
        let peer_clone = Arc::clone(&peer);
        let _ignored = std::thread::Builder::new()
            .name(format!("fr-ssh-helper-forward-{name}"))
            .spawn(move || {
                let mut last: Option<(Vec<u8>, u64)> = None;
                loop {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let (bytes, total) = collector_clone.snapshot_bytes();
                    let changed = last.as_ref().is_none_or(|(old_bytes, old_total)| {
                        *old_total != total || old_bytes.as_slice() != bytes.as_slice()
                    });
                    if changed {
                        last = Some((bytes.clone(), total));
                        let params = json!({
                            "tail": encode_base64(&bytes),
                            "totalBytes": total,
                        });
                        if peer_clone
                            .request("snapshot", params, Some(Duration::from_secs(30)))
                            .is_err()
                        {
                            break;
                        }
                    }
                    // Stop once the completion slot has been published and
                    // one final snapshot attempt ran.
                    if done
                        .state
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .is_some()
                    {
                        break;
                    }
                    let _outcome = fr_timeout::WaitToken::new().wait_for(Duration::from_millis(10));
                }
                // Keep the peer alive until the thread exits.
                drop(stop);
            });
        Ok(())
    }

    fn start_monitor(
        self: &Arc<Self>,
        id: String,
        record: Arc<ProcessRecord>,
        handle: Arc<SubprocessHandle>,
    ) {
        let manager = Arc::clone(self);
        let locked = record
            .captures
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let captures: Vec<(&'static str, Arc<ChildCapture>)> = locked
            .iter()
            .map(|(name, capture)| (*name, Arc::clone(capture)))
            .collect();
        drop(locked);
        let _ignored = std::thread::Builder::new()
            .name(format!("fr-ssh-helper-monitor-{id}"))
            .spawn(move || {
                let result = match handle.done() {
                    Ok(outcome) => {
                        // Give capture threads a bounded chance to finish
                        // draining the pipe tails.
                        let deadline = Instant::now() + Duration::from_millis(500);
                        for (_, capture) in &captures {
                            while !capture.done.load(Ordering::SeqCst) && Instant::now() < deadline
                            {
                                let _outcome =
                                    fr_timeout::WaitToken::new().wait_for(Duration::from_millis(5));
                            }
                            capture.stop.store(true, Ordering::SeqCst);
                        }
                        let mut spills = fr_ssh::schemas::Spills::default();
                        let mut collected = fr_ssh::schemas::Collected::default();
                        for (name, capture) in &captures {
                            let (tail, total) = capture.collector.snapshot_bytes();
                            capture.collector.seal();
                            let snapshot = OutputSnapshot {
                                tail: encode_base64(&tail),
                                total_bytes: total,
                            };
                            let read = capture.collector.read_from(0);
                            if *name == "stdout" {
                                collected.stdout = Some(snapshot);
                                spills.stdout = read.spill_path;
                            } else {
                                collected.stderr = Some(snapshot);
                                spills.stderr = read.spill_path;
                            }
                            let join = capture
                                .join
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .take();
                            if capture.done.load(Ordering::SeqCst)
                                && let Some(join) = join
                            {
                                let _ignored = join.join();
                            }
                        }
                        let done = Done {
                            outcome: Outcome {
                                exit_code: outcome.exit_code,
                                signal: outcome.signal,
                            },
                            spills,
                            collected,
                        };
                        Ok(done)
                    }
                    Err(error) => Err(RpcError::new(error)),
                };
                record.done_slot.publish(result);
                // dsh waits for the whole managed range before releasing
                // the record; keep the record visible for wait/terminate.
                if record.released.load(Ordering::SeqCst) {
                    return;
                }
                let _ = handle.wait_for_exit(None);
                if record.released.load(Ordering::SeqCst) {
                    return;
                }
                manager.remember_completed(&id, &record);
            });
    }

    /// Serves `process.done`: direct result with retained output snapshots.
    ///
    /// # Errors
    ///
    /// Returns unknown/not-started refusals or the original launch/process
    /// failure.
    pub fn done(&self, id: &str, token: &CancelToken) -> Result<Done, RpcError> {
        match self.resolve(id)? {
            HandleLookup::Completed(slot) => slot.wait(token),
            HandleLookup::Active(record) => {
                if !record.start_requested.load(Ordering::SeqCst) {
                    return Err(RpcError::new("SSH process has not started"));
                }
                record.done_slot.wait(token)
            }
        }
    }

    /// Serves `process.wait`: whether the managed range is empty.
    ///
    /// # Errors
    ///
    /// Returns unknown/not-started or cleanup failures.
    pub fn wait(&self, id: &str, token: &CancelToken) -> Result<bool, RpcError> {
        let record = match self.resolve(id)? {
            HandleLookup::Completed(_) => return Ok(true),
            HandleLookup::Active(record) => record,
        };
        if !record.start_requested.load(Ordering::SeqCst) {
            return Err(RpcError::new("SSH process was not started"));
        }
        let handle = record
            .ordinary
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(handle) = handle {
            loop {
                if token.is_aborted() {
                    return Ok(false);
                }
                if handle.wait_for_exit(Some(Instant::now() + Duration::from_millis(20))) {
                    return Ok(true);
                }
            }
        }
        let terminal = record
            .terminal
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(terminal) = terminal {
            terminal.terminate();
            terminal.wait_termination().map_err(RpcError::new)?;
            return Ok(true);
        }
        Err(RpcError::new("SSH process was not started"))
    }

    /// Serves `process.terminate`: terminates and awaits the managed range
    /// independently of output readers.
    ///
    /// # Errors
    ///
    /// Returns unknown-handle or native cleanup failures.
    pub fn terminate(&self, id: &str) -> Result<(), RpcError> {
        let record = match self.resolve(id)? {
            HandleLookup::Completed(_) => return Ok(()),
            HandleLookup::Active(record) => record,
        };
        record
            .controller
            .cancel("SSH process termination requested");
        let ordinary = record
            .ordinary
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let terminal = record
            .terminal
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match (ordinary, terminal) {
            (Some(handle), _) => {
                handle.terminate();
                loop {
                    if handle.wait_for_exit(Some(Instant::now() + Duration::from_millis(20))) {
                        return Ok(());
                    }
                }
            }
            (None, Some(handle)) => {
                handle.terminate();
                handle.wait_termination().map_err(RpcError::new)?;
                for join in record
                    .output_threads
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .drain(..)
                {
                    let _ignored = join.join();
                }
                let shell_activity = record
                    .request
                    .terminal
                    .as_ref()
                    .and_then(|terminal| terminal.shell_activity)
                    .unwrap_or(false);
                if shell_activity && !record.released.load(Ordering::SeqCst) {
                    self.remember_completed(id, &record);
                }
                Ok(())
            }
            (None, None) => {
                let _ignored = self.release(id);
                Ok(())
            }
        }
    }

    /// Serves one terminal operation by name.
    ///
    /// # Errors
    ///
    /// Returns handle-kind, shape or native terminal failures.
    pub fn terminal(
        &self,
        id: &str,
        operation: &str,
        value: Option<&Value>,
    ) -> Result<Value, RpcError> {
        let record = self.record(id)?;
        let terminal = record
            .terminal
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| RpcError::new("SSH handle does not own a terminal"))?;
        match operation {
            "write" => {
                let text = value
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::new("terminal.write requires a string value"))?;
                terminal.write(text).map_err(RpcError::new)?;
                Ok(Value::Null)
            }
            "inspect" => {
                let foreground = terminal.inspect_foreground().map_err(RpcError::new)?;
                foreground.map_or(Ok(Value::Null), |foreground| {
                    let group = u32::try_from(foreground.process_group_id).unwrap_or(1);
                    serde_json::to_value(Foreground {
                        process_group_id: group.max(1),
                        input_waiting: foreground.input_waiting,
                    })
                    .map_err(|error| RpcError::new(format!("foreground encode failed: {error}")))
                })
            }
            "activity" => serde_json::to_value(TerminalActivity {
                state: "unknown".to_owned(),
                revision: 0,
            })
            .map_err(|error| RpcError::new(format!("activity encode failed: {error}"))),
            "signal" => {
                let signal = value
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::new("terminal.signal requires a string value"))?;
                let pid = terminal.signal_foreground(signal).map_err(RpcError::new)?;
                Ok(json!(pid))
            }
            other => Err(RpcError::new(format!(
                "Unknown terminal operation: {other}"
            ))),
        }
    }

    /// Serves `terminal.resize`.
    ///
    /// # Errors
    ///
    /// Returns handle-kind or native resize failures.
    pub fn resize_terminal(&self, id: &str, cols: u64, rows: u64) -> Result<(), RpcError> {
        let record = self.record(id)?;
        let terminal = record
            .terminal
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| RpcError::new("SSH handle does not own a terminal"))?;
        let cols = u16::try_from(cols).map_err(|_error| RpcError::new("cols out of range"))?;
        let rows = u16::try_from(rows).map_err(|_error| RpcError::new("rows out of range"))?;
        terminal.resize(cols, rows).map_err(RpcError::new)
    }

    fn spawn_terminal_process(
        self: &Arc<Self>,
        id: &str,
        record: &Arc<ProcessRecord>,
        request: &SpawnRequest,
        terminal_request: &TerminalRequest,
        cwd: &str,
        terminal_stream: SecureStream,
    ) -> Result<u32, RpcError> {
        let mut env: Vec<(String, String)> = request
            .env
            .as_ref()
            .map(|map| {
                map.iter()
                    .filter_map(|(key, value)| value.clone().map(|value| (key.clone(), value)))
                    .collect()
            })
            .unwrap_or_default();
        if !env.iter().any(|(key, _)| key == "TERM") {
            env.push(("TERM".to_owned(), terminal_request.terminal_type.clone()));
        }
        let rows = u16::try_from(terminal_request.rows)
            .map_err(|_error| RpcError::new("terminal rows out of range"))?;
        let cols = u16::try_from(terminal_request.cols)
            .map_err(|_error| RpcError::new("terminal cols out of range"))?;
        let spec = TerminalSpawnSpec {
            argv: request.argv.clone(),
            cwd: Some(cwd.to_owned()),
            env,
            rows,
            cols,
            grace_ms: millis_f64(request.grace_ms),
        };
        let handle = spawn_terminal(&spec, Arc::new(ProcFs)).map_err(RpcError::new)?;
        let pid = handle.pid;
        let handle = Arc::new(handle);
        *record
            .terminal
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&handle));
        let (_out_reader, writer) = terminal_stream.split();
        if let Some(mut output) = handle.take_reader() {
            let mut writer = writer;
            let join = std::thread::Builder::new()
                .name("fr-ssh-helper-terminal-output".to_owned())
                .spawn(move || {
                    let mut buffer = vec![0_u8; 65_536];
                    loop {
                        match output.read(&mut buffer) {
                            Ok(0) | Err(_) => break,
                            Ok(count) => {
                                if writer.write_all(&buffer[..count]).is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    let _ignored = writer.flush();
                    let _ignored = writer.shutdown();
                })
                .map_err(|error| {
                    RpcError::new(format!("terminal output thread failed: {error}"))
                })?;
            record
                .output_threads
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(join);
        }
        let shell_activity = terminal_request.shell_activity.unwrap_or(false);
        let done_handle = Arc::clone(&handle);
        let done_record = Arc::clone(record);
        let manager = Arc::clone(self);
        let wait_id = id.to_owned();
        let _ignored = std::thread::Builder::new()
            .name("fr-ssh-helper-terminal-wait".to_owned())
            .spawn(move || {
                let outcome = done_handle.done();
                let done = Done {
                    outcome: Outcome {
                        exit_code: outcome.exit_code.and_then(|code| i32::try_from(code).ok()),
                        signal: outcome.signal,
                    },
                    spills: fr_ssh::schemas::Spills::default(),
                    collected: fr_ssh::schemas::Collected::default(),
                };
                done_record.done_slot.publish(Ok(done));
                if !shell_activity {
                    done_handle.terminate();
                    let _ = done_handle.wait_termination();
                    for join in done_record
                        .output_threads
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .drain(..)
                    {
                        let _ignored = join.join();
                    }
                    if !done_record.released.load(Ordering::SeqCst) {
                        manager.remember_completed(&wait_id, &done_record);
                    }
                }
            });
        Ok(pid)
    }

    /// Serves `terminal.environment`: the helper host's terminal facts.
    ///
    /// # Errors
    ///
    /// Never for the default POSIX helper.
    pub fn terminal_environment(&self) -> Result<Value, RpcError> {
        let default_shell = fr_config::process::var("SHELL")
            .ok()
            .filter(|value| !value.is_empty())
            .or_else(|| Some("/bin/bash".to_owned()));
        Ok(json!({
            "platform": "posix",
            "defaultShell": default_shell,
        }))
    }

    /// Serves `executable`: resolves a command in the helper's world.
    ///
    /// # Errors
    ///
    /// Returns the not-found remote code or the relative/absolute refusal.
    pub fn resolve_executable(&self, params: &Value) -> Result<String, RpcError> {
        let command = params
            .get("command")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("executable requires command"))?;
        if command.is_empty() {
            return Err(RpcError::new(
                "subprocess-local: executable must be non-empty",
            ));
        }
        let path = Path::new(command);
        if !path.is_absolute() && command.contains('/') {
            return Err(RpcError::new(format!(
                "subprocess-local: command \"{command}\" is a relative path; use an absolute path or a bare PATH name"
            )));
        }
        let is_executable = |candidate: &Path| -> bool {
            std::fs::metadata(candidate).is_ok_and(|metadata| {
                metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
            })
        };
        if path.is_absolute() {
            if is_executable(path) {
                return Ok(command.to_owned());
            }
            return Err(RpcError::remote(
                format!("subprocess-local: command \"{command}\" is not an executable file"),
                "SUBPROCESS_EXECUTABLE_NOT_FOUND",
            ));
        }
        let search_path = params
            .get("env")
            .and_then(Value::as_object)
            .and_then(|env| {
                env.iter().find_map(|(key, value)| {
                    (key == "PATH")
                        .then(|| value.as_str().map(str::to_owned))
                        .flatten()
                })
            })
            .or_else(|| fr_config::process::var("PATH").ok());
        if let Some(search_path) = search_path {
            for directory in std::env::split_paths(&search_path) {
                let candidate = directory.join(command);
                if is_executable(&candidate) {
                    return Ok(candidate.to_string_lossy().into_owned());
                }
            }
        }
        Err(RpcError::remote(
            format!("subprocess-local: command \"{command}\" was not found on PATH"),
            "SUBPROCESS_EXECUTABLE_NOT_FOUND",
        ))
    }

    /// Serves `process.done` lookup for terminal direct results and other
    /// record metadata.
    fn record(&self, id: &str) -> Result<Arc<ProcessRecord>, RpcError> {
        self.records
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .cloned()
            .ok_or_else(|| RpcError::new("Unknown or expired SSH process handle"))
    }

    /// Resolves an active record or its completed slot.
    ///
    /// Completion publishes the slot before removing the active record, so a
    /// completed record is never missing from both tables.
    fn resolve(&self, id: &str) -> Result<HandleLookup, RpcError> {
        let active = {
            let records = self.records.lock().unwrap_or_else(PoisonError::into_inner);
            records.get(id).cloned()
        };
        if let Some(record) = active {
            return Ok(HandleLookup::Active(record));
        }
        let completed = self
            .completed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .0
            .get(id)
            .cloned();
        completed
            .map(HandleLookup::Completed)
            .ok_or_else(|| RpcError::new("Unknown or expired SSH process handle"))
    }

    fn finish_failed(&self, id: &str, record: &Arc<ProcessRecord>) {
        let handle = record
            .ordinary
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(handle) = handle {
            handle.terminate();
            let _ = handle.wait_for_exit(None);
        }
        let handle = record
            .terminal
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(handle) = handle {
            handle.terminate();
            let _ = handle.wait_termination();
        }
        self.remember_completed(id, record);
    }

    fn remember_completed(&self, id: &str, record: &Arc<ProcessRecord>) {
        if record.released.swap(true, Ordering::SeqCst) {
            return;
        }
        let endpoints: Vec<Arc<Endpoint>> = record
            .endpoints
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain()
            .map(|(_, endpoint)| endpoint)
            .collect();
        for endpoint in endpoints {
            endpoint.close();
        }
        let _ignored = std::fs::remove_dir_all(&record.directory);
        {
            // Publish the completion slot before dropping the active record so
            // concurrent wait/done/terminate lookups never observe a gap.
            let mut completed = self
                .completed
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            completed
                .0
                .insert(id.to_owned(), Arc::clone(&record.done_slot));
            completed.1.push_back(id.to_owned());
            let cap = self.limit * 4;
            while completed.1.len() > cap {
                if let Some(old) = completed.1.pop_front() {
                    completed.0.remove(&old);
                }
            }
            drop(completed);
        }
        {
            let mut records = self.records.lock().unwrap_or_else(PoisonError::into_inner);
            if records
                .get(id)
                .is_some_and(|current| Arc::ptr_eq(current, record))
            {
                records.remove(id);
            }
        }
    }

    fn take_unstarted(&self, id: &str) -> Option<Arc<ProcessRecord>> {
        let mut records = self.records.lock().unwrap_or_else(PoisonError::into_inner);
        let record = records.get(id).cloned()?;
        if record.start_requested.load(Ordering::SeqCst) {
            drop(records);
            return None;
        }
        records.remove(id);
        drop(records);
        Some(record)
    }

    fn release(&self, id: &str) -> Result<(), RpcError> {
        let record = self
            .records
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
        let Some(record) = record else {
            return Ok(());
        };
        Self::release_record(&record)
    }

    fn release_record(record: &Arc<ProcessRecord>) -> Result<(), RpcError> {
        if record.released.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        record.controller.cancel("SSH process reservation closed");
        {
            let (stop, cond) = &*record.expiry_stop;
            *stop.lock().unwrap_or_else(PoisonError::into_inner) = true;
            cond.notify_all();
        }
        let endpoints: Vec<Arc<Endpoint>> = record
            .endpoints
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain()
            .map(|(_, endpoint)| endpoint)
            .collect();
        for endpoint in endpoints {
            endpoint.close();
        }
        let mut failure: Option<RpcError> = None;
        let handle = record
            .ordinary
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(handle) = handle {
            handle.terminate();
            let _ = handle.wait_for_exit(None);
        }
        let handle = record
            .terminal
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(handle) = handle {
            handle.terminate();
            if let Err(error) = handle.wait_termination() {
                failure = Some(RpcError::new(error));
            }
        }
        if record
            .ordinary
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_none()
            && record
                .terminal
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_none()
            && !record.start_requested.load(Ordering::SeqCst)
        {
            // unused reservation: nothing native to settle
        }
        let _ignored = std::fs::remove_dir_all(&record.directory);
        failure.map_or(Ok(()), Err)
    }

    /// Releases every owned record (lease expiry, transport EOF, or the
    /// explicit close operation).
    ///
    /// # Errors
    ///
    /// Returns the aggregate cleanup failure when any range could not be
    /// confirmed quiescent.
    pub fn close(&self) -> Result<(), RpcError> {
        if self.closing.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let ids: Vec<String> = self
            .records
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .cloned()
            .collect();
        let mut errors = Vec::new();
        for id in ids {
            if let Err(error) = self.release(&id) {
                errors.push(error.message);
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(RpcError::new(format!(
                "SSH remote process cleanup failed: {}",
                errors.join("; ")
            )))
        }
    }
}
