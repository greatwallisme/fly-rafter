// Rust guideline compliant 2026-12-19
//! The helper serving loop: strict hello handshake, lease touch checks,
//! request dispatch over the versioned protocol, and close cleanup.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use fr_ssh::protocol::{CancelToken, RequestHandler, RpcError, RpcPeer, SSH_PROTOCOL_VERSION};
use fr_ssh::schemas::{Hello, validate_remote_path};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::fs_ops::HelperFs;
use crate::process_ops::RemoteProcesses;
use crate::sandbox_ops::HelperSandbox;

static SIGNAL_FLAG: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn on_signal(_signal: libc::c_int) {
    SIGNAL_FLAG.store(true, Ordering::SeqCst);
}

#[expect(
    clippy::fn_to_numeric_cast_any,
    reason = "libc::signal takes the C handler as an integer-typed sighandler_t"
)]
fn install_signal_hooks() {
    #[cfg(unix)]
    {
        // SAFETY: the handler only stores to an atomic flag, which is
        // async-signal-safe, and the three signals are process termination
        // notifications owned by this helper process.
        #[expect(unsafe_code, reason = "std has no signal-handler installation")]
        unsafe {
            let handler = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
            libc::signal(libc::SIGTERM, handler);
            libc::signal(libc::SIGHUP, handler);
            libc::signal(libc::SIGINT, handler);
        }
    }
}

/// The helper process transport inputs.
pub struct HelperEntry {
    /// Authenticated request bytes from OpenSSH exec stdin.
    pub input: Box<dyn Read + Send>,
    /// Responses carried only by OpenSSH exec stdout.
    pub output: Box<dyn Write + Send>,
    /// Installed entry whose digest is compared by the client.
    pub entry_path: String,
    /// Whether the installed entry includes its own runtime (`executable`
    /// or `node-script`).
    pub kind: String,
}

impl std::fmt::Debug for HelperEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HelperEntry")
            .field("entry_path", &self.entry_path)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

struct CloseState {
    running: bool,
    result: Option<Result<(), String>>,
}

/// The shared helper state.
struct HelperState {
    fs: Arc<HelperFs>,
    sandbox: HelperSandbox,
    processes: Arc<RemoteProcesses>,
    root: PathBuf,
    entry_path: String,
    kind: String,
    initialized: AtomicBool,
    closing: AtomicBool,
    lease_ms: AtomicU64,
    lease_deadline: Mutex<Instant>,
    close_state: Mutex<CloseState>,
    close_ready: Condvar,
}

impl std::fmt::Debug for HelperState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HelperState")
            .field("kind", &self.kind)
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl HelperState {
    fn touch_lease(&self) {
        let millis = self.lease_ms.load(Ordering::SeqCst);
        *self
            .lease_deadline
            .lock()
            .unwrap_or_else(PoisonError::into_inner) =
            Instant::now() + Duration::from_millis(millis);
    }

    fn close(&self) -> Result<(), String> {
        {
            let mut state = self
                .close_state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(result) = &state.result {
                return result.clone();
            }
            if state.running {
                while state.running {
                    state = self
                        .close_ready
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                return state.result.clone().unwrap_or(Ok(()));
            }
            state.running = true;
        }
        let result = self.close_once();
        {
            let mut state = self
                .close_state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            state.running = false;
            state.result = Some(result.clone());
            drop(state);
            self.close_ready.notify_all();
        }
        result
    }

    fn close_once(&self) -> Result<(), String> {
        self.closing.store(true, Ordering::SeqCst);
        self.fs.close();
        let process_error = self.processes.close().err().map(|error| error.message);
        let remove_error = std::fs::remove_dir_all(&self.root)
            .err()
            .filter(|error| error.kind() != std::io::ErrorKind::NotFound)
            .map(|error| error.to_string());
        match (process_error, remove_error) {
            (None, None) => Ok(()),
            (Some(first), None) | (None, Some(first)) => Err(first),
            (Some(first), Some(second)) => Err(format!("{first}; {second}")),
        }
    }

    fn handle(&self, method: &str, params: Value, token: &CancelToken) -> Result<Value, RpcError> {
        if method == "hello" {
            return self.hello(&params);
        }
        if !self.initialized.load(Ordering::SeqCst) || self.closing.load(Ordering::SeqCst) {
            return Err(RpcError::new("SSH helper is not accepting operations"));
        }
        let empty_object = |params: &Value| -> Result<(), RpcError> {
            if params.is_null() || params.as_object().is_some_and(serde_json::Map::is_empty) {
                Ok(())
            } else {
                Err(RpcError::new("operation accepts no parameters"))
            }
        };
        match method {
            "heartbeat" => {
                empty_object(&params)?;
                self.touch_lease();
                Ok(Value::Null)
            }
            "close" => {
                empty_object(&params)?;
                self.close().map_err(RpcError::new)?;
                Ok(Value::Null)
            }
            "process.prepare" => self.processes.prepare(params),
            "process.start" => {
                let id = require_id(&params)?;
                self.processes.start(&id, token)
            }
            "process.done" => {
                let id = require_id(&params)?;
                let done = self.processes.done(&id, token)?;
                serde_json::to_value(done)
                    .map_err(|error| RpcError::new(format!("done encode failed: {error}")))
            }
            "process.wait" => {
                let id = require_id(&params)?;
                let settled = self.processes.wait(&id, token)?;
                Ok(json!(settled))
            }
            "process.terminate" => {
                let id = require_id(&params)?;
                self.processes.terminate(&id)?;
                Ok(Value::Null)
            }
            "terminal.environment" => {
                empty_object(&params)?;
                self.processes.terminal_environment()
            }
            "terminal.resize" => {
                let id = require_id(&params)?;
                let cols = params
                    .get("cols")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| RpcError::new("terminal.resize requires cols"))?;
                let rows = params
                    .get("rows")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| RpcError::new("terminal.resize requires rows"))?;
                self.processes.resize_terminal(&id, cols, rows)?;
                Ok(Value::Null)
            }
            "terminal.write" | "terminal.inspect" | "terminal.activity" | "terminal.signal" => {
                let id = require_id(&params)?;
                let operation = method
                    .strip_prefix("terminal.")
                    .expect("matched terminal prefix");
                let value = params.get("value");
                self.processes.terminal(&id, operation, value)
            }
            "executable" => {
                let path = self.processes.resolve_executable(&params)?;
                Ok(Value::String(path))
            }
            "sandbox" => self.sandbox.handle(&params, &self.fs),
            other if other.starts_with("fs.") => self.fs.handle(other, &params, token),
            other => Err(RpcError::new(format!(
                "Unknown SSH helper operation: {other}"
            ))),
        }
    }

    fn hello(&self, params: &Value) -> Result<Value, RpcError> {
        if self.initialized.load(Ordering::SeqCst) {
            return Err(RpcError::new("SSH helper handshake already completed"));
        }
        let Some(object) = params.as_object() else {
            return Err(RpcError::new("hello requires an object"));
        };
        let protocol = object
            .get("protocol")
            .and_then(Value::as_u64)
            .ok_or_else(|| RpcError::new("Invalid SSH helper protocol version"))?;
        if protocol != u64::from(SSH_PROTOCOL_VERSION) {
            return Err(RpcError::new("Invalid SSH helper protocol version"));
        }
        let workspace = object
            .get("workspace")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("hello requires workspace"))?;
        validate_remote_path(workspace, "workspace").map_err(RpcError::new)?;
        let lease_ms = object
            .get("leaseMs")
            .and_then(Value::as_u64)
            .ok_or_else(|| RpcError::new("hello requires leaseMs"))?;
        if !(3_000..=600_000).contains(&lease_ms) {
            return Err(RpcError::new(
                "hello leaseMs must be between 3000 and 600000",
            ));
        }
        let bootstrap_path = match object.get("bootstrapPath") {
            None | Some(Value::Null) => None,
            Some(Value::String(path)) => {
                validate_remote_path(path, "bootstrapPath").map_err(RpcError::new)?;
                Some(path.clone())
            }
            Some(_) => return Err(RpcError::new("hello bootstrapPath must be a string")),
        };
        if self.kind == "executable" && bootstrap_path.is_some() {
            return Err(RpcError::new(
                "Executable SSH helper uses its embedded PTC bootstrap",
            ));
        }
        let canonical_workspace = self.fs.set_workspace(workspace)?;
        self.lease_ms.store(lease_ms, Ordering::SeqCst);
        self.touch_lease();
        self.initialized.store(true, Ordering::SeqCst);
        let hash = sha256_file(&self.entry_path)?;
        let executable = std::env::current_exe()
            .ok()
            .and_then(|path| path.canonicalize().ok())
            .map_or_else(
                || self.entry_path.clone(),
                |path| path.to_string_lossy().into_owned(),
            );
        let platform = if cfg!(target_os = "macos") {
            "darwin".to_owned()
        } else {
            "linux".to_owned()
        };
        let bootstrap_hash = bootstrap_path
            .as_ref()
            .map(|path| sha256_file(path))
            .transpose()?;
        let hello = Hello {
            protocol: SSH_PROTOCOL_VERSION,
            hash,
            kind: self.kind.clone(),
            platform,
            node_version: format!("fr-ssh-helper {}", env!("CARGO_PKG_VERSION")),
            executable,
            root: self.root.to_string_lossy().into_owned(),
            workspace: canonical_workspace,
            bootstrap_hash,
        };
        serde_json::to_value(hello)
            .map_err(|error| RpcError::new(format!("hello encode failed: {error}")))
    }
}

fn require_id(params: &Value) -> Result<String, RpcError> {
    params
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| RpcError::new("process request requires id"))
}

fn sha256_file(path: &str) -> Result<String, RpcError> {
    let bytes = fr_fs_util::read_bounded(path, fr_fs_util::ARTIFACT_READ_LIMIT, "helper file read")
        .map_err(|error| RpcError::new(format!("artifact read failed for {path}: {error}")))?;
    let digest = Sha256::digest(&bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    Ok(out)
}

/// Runs the helper until its channel closes or its client lease expires.
///
/// # Errors
///
/// Returns startup failures (unsupported host, root/config creation) or
/// the close cleanup failure.
pub fn run_helper(entry: HelperEntry) -> Result<(), String> {
    if !cfg!(any(target_os = "linux", target_os = "macos")) {
        return Err("SSH helper requires a POSIX host".to_owned());
    }
    install_signal_hooks();
    SIGNAL_FLAG.store(false, Ordering::SeqCst);
    let fs = Arc::new(HelperFs::new()?);
    let sandbox = HelperSandbox::new()?;
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let root = std::env::temp_dir().join(format!("fr-ssh-helper-{}", &suffix[..12]));
    let processes = RemoteProcesses::new(root.clone(), Arc::clone(&fs))?;
    let state = Arc::new(HelperState {
        fs,
        sandbox,
        processes,
        root,
        entry_path: entry.entry_path,
        kind: entry.kind,
        initialized: AtomicBool::new(false),
        closing: AtomicBool::new(false),
        lease_ms: AtomicU64::new(30_000),
        lease_deadline: Mutex::new(Instant::now() + Duration::from_secs(30)),
        close_state: Mutex::new(CloseState {
            running: false,
            result: None,
        }),
        close_ready: Condvar::new(),
    });
    let handler_state = Arc::clone(&state);
    let handler: RequestHandler =
        Arc::new(move |method, params, token| handler_state.handle(method, params, &token));
    let peer = RpcPeer::new(
        entry.input,
        entry.output,
        64 * 1024 * 1024,
        128,
        Some(handler),
    );
    let (closed_sender, closed_receiver) = std::sync::mpsc::channel::<()>();
    peer.on_closed(Arc::new(move |_error| {
        let _ignored = closed_sender.send(());
    }));
    // Lease watchdog: expiry closes the transport, which runs close cleanup.
    {
        let state = Arc::clone(&state);
        let peer = Arc::clone(&peer);
        let _ignored = std::thread::Builder::new()
            .name("fr-ssh-helper-lease".to_owned())
            .spawn(move || {
                loop {
                    if peer.is_closed() {
                        return;
                    }
                    let deadline = *state
                        .lease_deadline
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    if Instant::now() >= deadline {
                        peer.close(&RpcError::new("SSH helper client lease expired"));
                        return;
                    }
                    let _outcome = fr_timeout::WaitToken::new().wait_for(Duration::from_millis(25));
                }
            });
    }
    // Termination signal watchdog.
    {
        let peer = Arc::clone(&peer);
        let _ignored = std::thread::Builder::new()
            .name("fr-ssh-helper-signal".to_owned())
            .spawn(move || {
                loop {
                    if peer.is_closed() {
                        return;
                    }
                    if SIGNAL_FLAG.load(Ordering::SeqCst) {
                        peer.close(&RpcError::new("SSH helper transport was terminated"));
                        return;
                    }
                    let _outcome = fr_timeout::WaitToken::new().wait_for(Duration::from_millis(25));
                }
            });
    }
    let _ignored = closed_receiver.recv();
    let result = state.close();
    drop(peer);
    result
}
