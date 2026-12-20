// Rust guideline compliant 2026-12-19
//! One non-reconnecting SSH session (dsh `SshConnection` 1:1).
//!
//! It spawns the OpenSSH master, verifies the helper handshake and artifact
//! digest, keeps the lease alive, forwards authenticated streams, and
//! disposes the remote helper before releasing the master.

use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::config::{Config, HelperLaunch};
use crate::protocol::{RpcError, RpcPeer, SSH_PROTOCOL_VERSION};
use crate::schemas::{Hello, StreamEndpoint};

/// One forwarded-stream address: the local path the consumer connects to
/// with [`crate::security::connect_client`] and the cleanup token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamAddress {
    /// Local socket path (or the direct remote path in in-process test
    /// transports).
    pub path: String,
    /// Connection-owned cleanup token.
    pub token: String,
}

/// The transport details distinguishing a real OpenSSH master from the
/// in-process direct-helper test transport.
pub trait ConnectionTransport: Send + Sync {
    /// Establishes one forwarded stream and returns the local endpoint path.
    ///
    /// # Errors
    ///
    /// Returns the forward/control failure.
    fn prepare_stream(
        &self,
        local: &str,
        remote: &str,
        timeout: Duration,
    ) -> Result<String, RpcError>;
    /// Tears down one stream forwarding reservation.
    fn release_stream(&self, local: &str, remote: &str, timeout: Duration);
    /// Terminates the helper transport process and joins it.
    fn terminate(&self, timeout: Duration);
    /// Whether this transport uses a temp directory that dispose removes.
    fn uses_temp_dir(&self) -> bool;
}

/// The real OpenSSH transport: a control-master child plus local Unix
/// socket forwards.
#[derive(Debug)]
struct SshTransport {
    host: String,
    control_path: PathBuf,
    request_timeout: Duration,
    child: Mutex<Option<Child>>,
}

impl SshTransport {
    fn run_control(&self, args: &[String], timeout: Duration) -> Result<(), RpcError> {
        let mut command = Command::new("ssh");
        command
            .arg("-S")
            .arg(&self.control_path)
            .args(args)
            .arg(&self.host)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command
            .spawn()
            .map_err(|error| RpcError::new(format!("SSH control command failed: {error}")))?;
        let deadline = Instant::now() + timeout;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if status.success() {
                        return Ok(());
                    }
                    return Err(RpcError::new(format!(
                        "SSH control command failed with {status}"
                    )));
                }
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ignored = terminate_child(&mut child, Duration::from_secs(1));
                        return Err(RpcError::new("SSH control command timed out"));
                    }
                    let _outcome = fr_timeout::WaitToken::new().wait_for(Duration::from_millis(5));
                }
                Err(error) => {
                    let _ignored = terminate_child(&mut child, Duration::from_secs(1));
                    return Err(RpcError::new(format!(
                        "SSH control command failed: {error}"
                    )));
                }
            }
        }
    }
}

impl ConnectionTransport for SshTransport {
    fn prepare_stream(
        &self,
        local: &str,
        remote: &str,
        timeout: Duration,
    ) -> Result<String, RpcError> {
        let args = vec![
            "-O".to_owned(),
            "forward".to_owned(),
            "-o".to_owned(),
            "ExitOnForwardFailure=yes".to_owned(),
            "-L".to_owned(),
            format!("{local}:{remote}"),
        ];
        self.run_control(&args, timeout.min(self.request_timeout))?;
        Ok(local.to_owned())
    }

    fn release_stream(&self, local: &str, remote: &str, timeout: Duration) {
        let args = vec![
            "-O".to_owned(),
            "cancel".to_owned(),
            "-L".to_owned(),
            format!("{local}:{remote}"),
        ];
        let _ignored = self.run_control(&args, timeout.min(self.request_timeout));
        let _ignored = std::fs::remove_file(local);
    }

    fn terminate(&self, timeout: Duration) {
        let mut slot = self.child.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(child) = slot.as_mut() {
            let _ignored = terminate_child(child, timeout);
        }
        *slot = None;
    }

    fn uses_temp_dir(&self) -> bool {
        true
    }
}

/// The direct in-process helper transport used by acceptance tests (no
/// OpenSSH forward: the helper's private Unix sockets are already local).
#[derive(Debug)]
struct DirectTransport {
    child: Mutex<Option<Child>>,
}

impl ConnectionTransport for DirectTransport {
    fn prepare_stream(
        &self,
        _local: &str,
        remote: &str,
        _timeout: Duration,
    ) -> Result<String, RpcError> {
        Ok(remote.to_owned())
    }

    fn release_stream(&self, _local: &str, _remote: &str, _timeout: Duration) {}

    fn terminate(&self, timeout: Duration) {
        let mut slot = self.child.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(child) = slot.as_mut() {
            let _ignored = terminate_child(child, timeout);
        }
        *slot = None;
    }

    fn uses_temp_dir(&self) -> bool {
        false
    }
}

fn terminate_child(child: &mut Child, timeout: Duration) -> Result<(), String> {
    #[cfg(unix)]
    {
        let pid = child.id().cast_signed();
        // SAFETY: the pid came from a live Child handle owned by the caller;
        // signaling it with SIGTERM is the documented graceful stop path.
        #[expect(unsafe_code, reason = "std has no graceful Child::terminate")]
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
    }
    #[cfg(not(unix))]
    {
        let _ignored = child.kill();
    }
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return Ok(()),
            Ok(None) if Instant::now() < deadline => {
                let _outcome = fr_timeout::WaitToken::new().wait_for(Duration::from_millis(5));
            }
            Ok(None) => {
                let _ignored = child.kill();
                let _ignored = child.wait();
                return Ok(());
            }
            Err(error) => {
                let _ignored = child.kill();
                let _ignored = child.wait();
                return Err(error.to_string());
            }
        }
    }
}

/// Shell-quotes one command word for the remote OpenSSH exec command.
#[must_use]
pub fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Builds the remote helper command exactly like dsh `SshConnection.start`.
#[must_use]
pub fn launch_command(config: &Config) -> String {
    match &config.launch {
        HelperLaunch::NodeScript { node, .. } => format!(
            "{} '--disable-sigusr1' {}",
            shell_quote(node),
            shell_quote(&config.helper)
        ),
        HelperLaunch::Executable => format!(
            "NODE_OPTIONS='--disable-sigusr1' {}",
            shell_quote(&config.helper)
        ),
    }
}

/// The argv passed to the local `ssh` binary, including the trailing remote
/// command.
#[must_use]
pub fn ssh_master_args(config: &Config, control_path: &str) -> Vec<String> {
    vec![
        "-T".to_owned(),
        "-M".to_owned(),
        "-S".to_owned(),
        control_path.to_owned(),
        "-o".to_owned(),
        "ControlPersist=no".to_owned(),
        "-o".to_owned(),
        "BatchMode=yes".to_owned(),
        "-o".to_owned(),
        "StrictHostKeyChecking=yes".to_owned(),
        "-o".to_owned(),
        "ForwardAgent=no".to_owned(),
        "-o".to_owned(),
        "ClearAllForwardings=yes".to_owned(),
        "-o".to_owned(),
        "ServerAliveInterval=10".to_owned(),
        "-o".to_owned(),
        "ServerAliveCountMax=3".to_owned(),
        config.host.clone(),
        launch_command(config),
    ]
}

#[derive(Debug)]
struct ConnectionState {
    failure: Option<RpcError>,
    closed: bool,
    disposing: bool,
}

/// One non-reconnecting SSH session; loss invalidates all active
/// operations.
pub struct Connection {
    config: Config,
    peer: Arc<RpcPeer>,
    hello: Hello,
    transport: Arc<dyn ConnectionTransport>,
    temp_dir: Option<PathBuf>,
    state: Arc<(Mutex<ConnectionState>, Condvar)>,
    heartbeat_stop: Arc<(Mutex<bool>, Condvar)>,
    heartbeat_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    streams: Mutex<HashMap<String, (String, String)>>,
    next_stream: AtomicU64,
    closed: Arc<AtomicBool>,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("hello", &self.hello)
            .finish_non_exhaustive()
    }
}

fn mark_failed(
    state: &Arc<(Mutex<ConnectionState>, Condvar)>,
    heartbeat_stop: &Arc<(Mutex<bool>, Condvar)>,
    closed: &Arc<AtomicBool>,
    transport: &Arc<dyn ConnectionTransport>,
    error: RpcError,
) {
    {
        let mut guard = state.0.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.failure.is_none() {
            guard.failure = Some(error);
        }
        guard.closed = true;
    }
    state.1.notify_all();
    closed.store(true, Ordering::SeqCst);
    *heartbeat_stop
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = true;
    heartbeat_stop.1.notify_all();
    transport.terminate(Duration::from_secs(1));
}

impl Connection {
    /// Connects to the configured OpenSSH host, verifies the helper
    /// handshake and starts the heartbeat.
    ///
    /// # Errors
    ///
    /// Returns validation, spawn, handshake, digest or configuration-shape
    /// failures.
    pub fn start(config: Config) -> Result<Arc<Self>, RpcError> {
        Config::ensure_posix_client().map_err(RpcError::new)?;
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let directory = std::env::temp_dir().join(format!("fr-ssh-{}", &suffix[..12]));
        std::fs::create_dir(&directory).map_err(|error| {
            RpcError::new(format!("SSH temp directory creation failed: {error}"))
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ignored =
                std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700));
        }
        let control_path = directory.join("master");
        let control_text = control_path.to_string_lossy().into_owned();
        let args = ssh_master_args(&config, &control_text);
        let mut child = match Command::new("ssh")
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(error) => {
                let _ignored = std::fs::remove_dir_all(&directory);
                return Err(RpcError::new(format!("SSH process spawn failed: {error}")));
            }
        };
        let Some(stdin) = child.stdin.take() else {
            let _ignored = terminate_child(&mut child, Duration::from_secs(1));
            let _ignored = std::fs::remove_dir_all(&directory);
            return Err(RpcError::new("SSH stdin pipe unavailable"));
        };
        let Some(stdout) = child.stdout.take() else {
            let _ignored = terminate_child(&mut child, Duration::from_secs(1));
            let _ignored = std::fs::remove_dir_all(&directory);
            return Err(RpcError::new("SSH stdout pipe unavailable"));
        };
        if let Some(mut stderr) = child.stderr.take() {
            let _ignored = std::thread::Builder::new()
                .name("fr-ssh-stderr".to_owned())
                .spawn(move || {
                    let mut sink = [0_u8; 4096];
                    while matches!(stderr.read(&mut sink), Ok(count) if count > 0) {}
                });
        }
        let transport: Arc<dyn ConnectionTransport> = Arc::new(SshTransport {
            host: config.host.clone(),
            control_path,
            request_timeout: Duration::from_millis(config.request_timeout_ms),
            child: Mutex::new(Some(child)),
        });
        Self::bootstrap(config, transport, stdout, stdin, Some(directory))
    }

    /// Connects directly to a locally spawned helper executable (the
    /// acceptance-test transport; no OpenSSH forwarding).
    ///
    /// # Errors
    ///
    /// Returns spawn, handshake or digest failures.
    pub fn connect_direct(config: Config) -> Result<Arc<Self>, RpcError> {
        let mut command = Command::new(&config.helper);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command
            .spawn()
            .map_err(|error| RpcError::new(format!("SSH helper spawn failed: {error}")))?;
        let Some(stdin) = child.stdin.take() else {
            let _ignored = terminate_child(&mut child, Duration::from_secs(1));
            return Err(RpcError::new("SSH helper stdin pipe unavailable"));
        };
        let Some(stdout) = child.stdout.take() else {
            let _ignored = terminate_child(&mut child, Duration::from_secs(1));
            return Err(RpcError::new("SSH helper stdout pipe unavailable"));
        };
        if let Some(mut stderr) = child.stderr.take() {
            let _ignored = std::thread::Builder::new()
                .name("fr-ssh-helper-stderr".to_owned())
                .spawn(move || {
                    let mut sink = [0_u8; 4096];
                    while matches!(stderr.read(&mut sink), Ok(count) if count > 0) {}
                });
        }
        let transport: Arc<dyn ConnectionTransport> = Arc::new(DirectTransport {
            child: Mutex::new(Some(child)),
        });
        Self::bootstrap(config, transport, stdout, stdin, None)
    }

    fn bootstrap(
        config: Config,
        transport: Arc<dyn ConnectionTransport>,
        stdout: impl Read + Send + 'static,
        stdin: impl std::io::Write + Send + 'static,
        temp_dir: Option<PathBuf>,
    ) -> Result<Arc<Self>, RpcError> {
        let max_frame = usize::try_from(config.max_frame_bytes).unwrap_or(usize::MAX);
        let max_pending = usize::try_from(config.max_pending).unwrap_or(usize::MAX);
        let peer = RpcPeer::new(
            Box::new(stdout),
            Box::new(stdin),
            max_frame,
            max_pending,
            None,
        );
        let mut params = json!({
            "protocol": SSH_PROTOCOL_VERSION,
            "workspace": config.workspace,
            "leaseMs": config.lease_ms,
        });
        if let HelperLaunch::NodeScript {
            bootstrap_path: Some(path),
            ..
        } = &config.launch
        {
            params["bootstrapPath"] = json!(path);
        }
        let hello_result = peer
            .request(
                "hello",
                params,
                Some(Duration::from_millis(config.request_timeout_ms)),
            )
            .and_then(|value| {
                let hello: Hello = serde_json::from_value(value)
                    .map_err(|error| RpcError::new(format!("Invalid SSH helper hello: {error}")))?;
                hello.validate().map_err(RpcError::new)?;
                if hello.hash != config.helper_hash {
                    return Err(RpcError::new(
                        "SSH helper digest differs from the configured artifact",
                    ));
                }
                if hello.kind != config.launch.kind_word() {
                    return Err(RpcError::new(
                        "SSH helper runtime differs from the configured launch kind",
                    ));
                }
                let expected_bootstrap = match &config.launch {
                    HelperLaunch::NodeScript { bootstrap_hash, .. } => bootstrap_hash.clone(),
                    HelperLaunch::Executable => None,
                };
                if hello.bootstrap_hash != expected_bootstrap {
                    return Err(RpcError::new(
                        "SSH PTC bootstrap digest differs from the configured artifact",
                    ));
                }
                Ok(hello)
            });
        let hello = match hello_result {
            Ok(hello) => hello,
            Err(error) => {
                peer.close(&error);
                transport.terminate(Duration::from_secs(1));
                if let Some(directory) = &temp_dir {
                    let _ignored = std::fs::remove_dir_all(directory);
                }
                return Err(error);
            }
        };
        let state = Arc::new((
            Mutex::new(ConnectionState {
                failure: None,
                closed: false,
                disposing: false,
            }),
            Condvar::new(),
        ));
        let heartbeat_stop = Arc::new((Mutex::new(false), Condvar::new()));
        let closed = Arc::new(AtomicBool::new(false));
        {
            let state = Arc::clone(&state);
            let heartbeat_stop = Arc::clone(&heartbeat_stop);
            let closed = Arc::clone(&closed);
            let transport = Arc::clone(&transport);
            peer.on_closed(Arc::new(move |error| {
                mark_failed(&state, &heartbeat_stop, &closed, &transport, error.clone());
            }));
        }
        let connection = Arc::new(Self {
            config,
            peer,
            hello,
            transport,
            temp_dir,
            state,
            heartbeat_stop,
            heartbeat_thread: Mutex::new(None),
            streams: Mutex::new(HashMap::new()),
            next_stream: AtomicU64::new(0),
            closed,
        });
        connection.spawn_heartbeat();
        Ok(connection)
    }

    fn spawn_heartbeat(self: &Arc<Self>) {
        let interval = Duration::from_millis((self.config.lease_ms / 3).max(1));
        let lease = self.config.lease_ms;
        let peer = Arc::clone(&self.peer);
        let stop = Arc::clone(&self.heartbeat_stop);
        let state = Arc::clone(&self.state);
        let closed = Arc::clone(&self.closed);
        let transport = Arc::clone(&self.transport);
        let handle = std::thread::Builder::new()
            .name("fr-ssh-heartbeat".to_owned())
            .spawn(move || {
                loop {
                    let stopped = {
                        let flag = stop.0.lock().unwrap_or_else(PoisonError::into_inner);
                        if *flag {
                            true
                        } else {
                            let (flag, _) = stop
                                .1
                                .wait_timeout(flag, interval)
                                .unwrap_or_else(PoisonError::into_inner);
                            *flag
                        }
                    };
                    if stopped || closed.load(Ordering::SeqCst) {
                        break;
                    }
                    if let Err(error) = peer.request(
                        "heartbeat",
                        json!({}),
                        Some(Duration::from_millis((lease / 2).max(1))),
                    ) {
                        if !closed.load(Ordering::SeqCst) {
                            mark_failed(&state, &stop, &closed, &transport, error);
                        }
                        break;
                    }
                }
            })
            .ok();
        *self
            .heartbeat_thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = handle;
    }

    /// The verified helper coordinates.
    #[must_use]
    pub const fn hello(&self) -> &Hello {
        &self.hello
    }

    /// The deployment config this connection serves.
    #[must_use]
    pub const fn config(&self) -> &Config {
        &self.config
    }

    /// The verified remote PTC launch configuration.
    ///
    /// # Errors
    ///
    /// Returns the unconfigured script-bootstrap refusal before readiness.
    pub fn ptc_launch(&self) -> Result<Value, RpcError> {
        match &self.config.launch {
            HelperLaunch::Executable => Ok(json!({
                "kind": "embedded",
                "executable": self.hello.executable,
            })),
            HelperLaunch::NodeScript {
                bootstrap_path: Some(path),
                ..
            } => Ok(json!({
                "kind": "node-script",
                "executable": self.hello.executable,
                "bootstrapPath": path,
            })),
            HelperLaunch::NodeScript {
                bootstrap_path: None,
                ..
            } => Err(RpcError::new(
                "SSH PTC requires a verified bootstrapPath and bootstrapHash",
            )),
        }
    }

    fn assert_open(&self) -> Result<(), RpcError> {
        let guard = self.state.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(failure) = &guard.failure {
            return Err(failure.clone());
        }
        if guard.closed {
            drop(guard);
            return Err(RpcError::new("SSH connection is closed"));
        }
        drop(guard);
        Ok(())
    }

    /// Sends one helper operation; cancellation never replays an ambiguous
    /// mutation. `wait` lets a process observation outlast the
    /// administrative deadline.
    ///
    /// # Errors
    ///
    /// Returns the transport/remote failure.
    pub fn request(&self, method: &str, params: Value, wait: bool) -> Result<Value, RpcError> {
        self.assert_open()?;
        let timeout = if wait {
            None
        } else {
            Some(Duration::from_millis(self.config.request_timeout_ms))
        };
        self.peer.request(method, params, timeout)
    }

    fn assert_open_again(&self) -> Result<(), RpcError> {
        self.assert_open()
    }

    /// Sends one helper operation with an optional external cancellation
    /// flag/reason pair (the plugin `request-cancel` arm).
    ///
    /// # Errors
    ///
    /// Returns the transport/remote/cancel failure.
    pub fn request_cancelable(
        &self,
        method: &str,
        params: Value,
        wait: bool,
        cancel: Option<&crate::protocol::CancelPair>,
    ) -> Result<Value, RpcError> {
        self.assert_open()?;
        let timeout = if wait {
            None
        } else {
            Some(Duration::from_millis(self.config.request_timeout_ms))
        };
        self.peer
            .request_cancelable(method, params, timeout, cancel)
    }

    /// Prepares one authenticated stream forwarding address. The consumer
    /// connects to `path` and performs the capability handshake with
    /// [`crate::security::connect_client`].
    ///
    /// # Errors
    ///
    /// Returns path-validation, forward or closed-connection failures.
    pub fn prepare_stream_address(
        &self,
        endpoint: &StreamEndpoint,
    ) -> Result<StreamAddress, RpcError> {
        self.assert_open()?;
        if let Err(error) = endpoint.validate() {
            return Err(RpcError::new(error));
        }
        let root_prefix = format!("{}/", self.hello.root);
        if !endpoint.path.starts_with(&root_prefix)
            || endpoint
                .path
                .bytes()
                .any(|byte| matches!(byte, b':' | b'\r' | b'\n' | 0))
        {
            return Err(RpcError::new("SSH helper returned an invalid stream path"));
        }
        self.assert_open_again()?;
        let index = self.next_stream.fetch_add(1, Ordering::SeqCst);
        let token = format!("s{index}");
        let local = self
            .temp_dir
            .as_ref()
            .map_or_else(String::new, |directory| {
                directory.join(&token).to_string_lossy().into_owned()
            });
        let timeout = Duration::from_millis(self.config.request_timeout_ms);
        let result = match self
            .transport
            .prepare_stream(&local, &endpoint.path, timeout)
        {
            Ok(path) => path,
            Err(error) => {
                self.transport
                    .release_stream(&local, &endpoint.path, timeout);
                return Err(error);
            }
        };
        if let Err(error) = self.assert_open_again() {
            self.transport
                .release_stream(&local, &endpoint.path, timeout);
            return Err(error);
        }
        self.streams
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(token.clone(), (local, endpoint.path.clone()));
        Ok(StreamAddress {
            path: result,
            token,
        })
    }

    /// Releases one stream forwarding reservation.
    pub fn release_stream(&self, token: &str) {
        let reservation = self
            .streams
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(token);
        if let Some((local, remote)) = reservation {
            self.transport.release_stream(
                &local,
                &remote,
                Duration::from_millis(self.config.request_timeout_ms),
            );
        }
    }

    /// Tears down the helper's remote managed ranges before releasing the
    /// SSH master when reachable.
    ///
    /// # Errors
    ///
    /// Reserved for the close-request refusal; cleanup still completes.
    pub fn dispose(&self) -> Result<(), RpcError> {
        {
            let mut guard = self.state.0.lock().unwrap_or_else(PoisonError::into_inner);
            if guard.disposing {
                while guard.disposing {
                    guard = self
                        .state
                        .1
                        .wait(guard)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                return Ok(());
            }
            guard.disposing = true;
            guard.closed = true;
        }
        self.closed.store(true, Ordering::SeqCst);
        *self
            .heartbeat_stop
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = true;
        self.heartbeat_stop.1.notify_all();
        let failure = self
            .state
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .failure
            .clone();
        if failure.is_none() {
            let _ignored = self.peer.request(
                "close",
                json!({}),
                Some(Duration::from_millis(self.config.request_timeout_ms)),
            );
        }
        self.peer.close(&RpcError::new("SSH connection is closed"));
        let heartbeat = self
            .heartbeat_thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(handle) = heartbeat {
            let _ignored = handle.join();
        }
        let reservations: Vec<(String, String)> = self
            .streams
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain()
            .map(|(_, pair)| pair)
            .collect();
        for (local, remote) in reservations {
            self.transport.release_stream(
                &local,
                &remote,
                Duration::from_millis(self.config.request_timeout_ms),
            );
        }
        self.transport
            .terminate(Duration::from_millis(self.config.request_timeout_ms));
        if self.transport.uses_temp_dir()
            && let Some(directory) = &self.temp_dir
        {
            let _ignored = std::fs::remove_dir_all(directory);
        }
        let mut guard = self.state.0.lock().unwrap_or_else(PoisonError::into_inner);
        guard.disposing = false;
        drop(guard);
        self.state.1.notify_all();
        Ok(())
    }
}
