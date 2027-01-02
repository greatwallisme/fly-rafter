// Rust guideline compliant 2026-12-31
//! The web terminal domain over the fr PTY kernel (dsh
//! `api/terminal-controller`).
//!
//! Every sidebar terminal owns one `LocalPtySession` directly: user
//! terminals run the execution environment's default shell with the
//! person's startup files, and Agent terminals carry `origin=agent` and
//! an input-control flag that passes to the person on their first typed
//! input and returns on a hand-back. The dsh headless-xterm screen is the
//! session's retained scrollback projection (plain text) with the raw PTY
//! transcript available for the ANSI attach projection; the dsh output
//! stream is a per-attach scrollback diff on the adapter-poll rhythm.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::{Value, json};

use crate::terminal::{TerminalSpawnSpec, spawn_terminal};
use crate::terminal_session::{
    LocalPtySession, ReadPage, SessionConfig, SessionStatus, ShellDialect, wait_close,
};

pub(crate) mod agent;

pub use agent::AgentTerminalHandle;
pub(crate) use agent::{AgentTerminalError, AgentTerminalErrorCode, AgentTerminalLaunch};

/// Maximum retained terminals and pending allocations per Session (the
/// dsh `maxTerminals` default).
pub const MAX_TERMINALS: usize = 8;
/// Maximum running Agent-controlled terminals per Session (the dsh
/// `maxAgentTerminals` default).
pub const MAX_AGENT_TERMINALS: usize = 4;
/// Maximum terminal width in columns (the dsh `maxCols` default).
pub const MAX_COLS: u16 = 500;
/// Maximum terminal height in rows (the dsh `maxRows` default).
pub const MAX_ROWS: u16 = 200;
/// Screen history rows retained for reconnecting clients (the dsh
/// `scrollback` default).
pub const SCROLLBACK_ROWS: usize = 1000;
/// Maximum queued UTF-8 frame bytes per output follower and in the
/// input buffer (the dsh `maxBufferedBytes` default).
pub const MAX_BUFFERED_BYTES: usize = 2 * 1024 * 1024;
/// Maximum raw UTF-8 bytes per input command (the dsh `maxInputBytes`
/// default).
pub const MAX_INPUT_BYTES: usize = 64 * 1024;
/// The spawn dimensions the create request must stay inside; the dsh
/// dimensions floor (`cols >= 2`, `rows >= 1`).
const MIN_COLS: u16 = 2;
const MIN_ROWS: u16 = 1;
/// The default complete screen-read bound for user terminals.
const USER_MAX_READ_BYTES: usize = 256 * 1024;
/// The default provider termination grace (the dsh `disposeGraceMs`).
const DISPOSE_GRACE_MS: f64 = 1000.0;
/// The same grace in the session-config integer vocabulary.
const DISPOSE_GRACE_MS_U64: u64 = 1000;

/// Whether a terminal title fits the dsh `terminalTitle` limit: non-blank
/// after trim and at most 120 UTF-16 code units (JavaScript `length`).
#[must_use]
pub(crate) fn terminal_title_allowed(title: &str) -> bool {
    !title.trim().is_empty() && title.encode_utf16().count() <= 120
}

/// One verified shell profile (the dsh `TerminalShell`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalShell {
    /// The resolved executable path.
    pub path: String,
    /// The arguments passed to the interactive shell.
    pub args: Vec<String>,
    /// The user-visible profile name (the executable's basename).
    pub name: String,
}

impl TerminalShell {
    /// The wire document (the dsh value shape verbatim).
    #[must_use]
    pub fn to_value(&self) -> Value {
        json!({ "path": self.path, "args": self.args, "name": self.name })
    }
}

/// Resolves one candidate into a verified profile (the dsh `profile`):
/// the args follow the executable-kind table verbatim (cmd runs bare,
/// pwsh/powershell pass `-NoLogo`, everything else runs interactive).
///
/// # Errors
///
/// The subprocess resolver's refusal (not found, relative path).
fn resolve_profile_candidate(command: &str) -> Result<TerminalShell, String> {
    let path = crate::subprocess::resolve_executable(command)?;
    Ok(profile(&path))
}

/// Builds the profile from one verified path (the dsh `profile`).
#[must_use]
pub(crate) fn profile(path: &str) -> TerminalShell {
    let name = executable_name(path);
    let kind = shell_kind(&name);
    let args: Vec<String> = if kind == "cmd" {
        Vec::new()
    } else if kind == "pwsh" || kind == "powershell" {
        vec!["-NoLogo".to_owned()]
    } else {
        vec!["-i".to_owned()]
    };
    TerminalShell {
        path: path.to_owned(),
        args,
        name,
    }
}

/// The path's basename on either separator convention (the dsh
/// `executableName`).
#[must_use]
fn executable_name(path: &str) -> String {
    let slash = path.rfind('/').map_or(0, |index| index + 1);
    let backslash = path.rfind('\\').map_or(0, |index| index + 1);
    path[slash.max(backslash)..].to_owned()
}

/// The kind word (the dsh `shellKind`: the lowercase name with `.exe`
/// stripped).
#[must_use]
pub(crate) fn shell_kind(name: &str) -> String {
    let lower = name.to_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower).to_owned()
}

/// Finds one discovered shell by executable name or path, ignoring case
/// and `.exe` (the dsh `findShell`).
#[must_use]
pub(crate) fn find_shell(shells: &[TerminalShell], name: &str) -> Option<TerminalShell> {
    let kind = shell_kind(name);
    shells
        .iter()
        .find(|shell| shell_kind(&shell.path) == kind)
        .cloned()
}

/// Lists the verified candidates with the default shell first, one per
/// executable kind (the dsh `discoverShells`).
///
/// PATH lookup can reach the same kind through another directory, so
/// the earliest entry per kind wins.
#[must_use]
pub fn discover_shells(candidates: &[&str]) -> Vec<TerminalShell> {
    let mut shells: Vec<TerminalShell> = Vec::new();
    if let Ok(default) = default_shell_profile() {
        shells.push(default);
    }
    for candidate in candidates {
        if let Ok(shell) = resolve_profile_candidate(candidate) {
            let kind = shell_kind(&shell.name);
            if !shells.iter().any(|shell| shell_kind(&shell.name) == kind) {
                shells.push(shell);
            }
        }
    }
    shells
}

/// The configured default profile (the dsh `resolveShell` environment
/// default arm): the bash-dialect default on POSIX, pwsh on Windows.
///
/// # Errors
///
/// The resolver's refusal when the default executable is unavailable.
pub(crate) fn default_shell_profile() -> Result<TerminalShell, String> {
    if cfg!(windows) {
        let path = crate::terminal_bash::resolve_pwsh_path()?;
        Ok(profile(&path))
    } else {
        let path = crate::subprocess::resolve_executable(crate::terminal_bash::DEFAULT_BASH_SHELL)?;
        Ok(profile(&path))
    }
}

/// One terminal's published metadata (the dsh `WebTerminalInfo`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebTerminalInfo {
    /// The caller-generated identity.
    pub id: String,
    /// The display title (the initial shell name or the rename).
    pub title: String,
    /// The verified shell profile.
    pub shell: TerminalShell,
    /// The initial working directory; shell changes never update it.
    pub cwd: String,
    /// The live column count.
    pub cols: u16,
    /// The live row count.
    pub rows: u16,
    /// The process state word (`running` / `exited` / `failed`).
    pub state: &'static str,
    /// The exit code once exited (`null` under a signal).
    pub exit_code: Option<i64>,
    /// The transport failure text once failed.
    pub error: Option<String>,
    /// Party that created the terminal (`user` or `agent`).
    pub origin: &'static str,
    /// Input owner (`user` or `agent`).
    pub control: &'static str,
    /// True once the Agent gave up a terminal the person took over.
    pub agent_released: bool,
    /// Sandbox mode an Agent terminal started under.
    pub sandbox_mode: Option<&'static str>,
}

impl WebTerminalInfo {
    /// The wire document (the dsh value shape verbatim, including the
    /// absent-when-null `error` and optional Agent fields).
    #[must_use]
    pub fn to_value(&self) -> Value {
        let mut object = json!({
            "id": self.id,
            "title": self.title,
            "shell": self.shell.to_value(),
            "cwd": self.cwd,
            "cols": i64::from(self.cols),
            "rows": i64::from(self.rows),
            "state": self.state,
            "exitCode": self.exit_code.map_or(Value::Null, |code| json!(code)),
            "origin": self.origin,
            "control": self.control,
        });
        if let Some(error) = &self.error {
            object["error"] = json!(error);
        }
        if self.agent_released {
            object["agentReleased"] = json!(true);
        }
        if let Some(mode) = self.sandbox_mode {
            object["sandboxMode"] = json!(mode);
        }
        object
    }
}

/// The environment read (the dsh `TerminalEnvironment`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalEnvironment {
    /// The session's current directory (read without validation).
    pub cwd: String,
}

impl TerminalEnvironment {
    /// The wire document (the limits ride the deployment constants).
    #[must_use]
    pub fn to_value(&self) -> Value {
        json!({
            "cwd": self.cwd,
            "maxInputBytes": MAX_INPUT_BYTES,
            "maxBufferedBytes": MAX_BUFFERED_BYTES,
            "maxCols": MAX_COLS,
            "maxRows": MAX_ROWS,
            "scrollback": SCROLLBACK_ROWS,
        })
    }
}

/// One typed input refusal (the dsh `RemoteError` projection onto the
/// wire value shape).
#[derive(Debug, Clone)]
pub struct BrowserFailure {
    /// The dsh error code word.
    pub code: &'static str,
    /// The dsh message text.
    pub message: &'static str,
    /// The details document (the dsh details map values).
    pub details: Value,
}

impl BrowserFailure {
    /// `terminal/unavailable` with the closing-or-missing text.
    #[must_use]
    pub fn unavailable(message: &'static str) -> Self {
        Self {
            code: "terminal/unavailable",
            message,
            details: json!({}),
        }
    }

    /// `terminal/limit-reached` with the limit detail.
    #[must_use]
    pub fn limit_reached(limit: usize) -> Self {
        Self {
            code: "terminal/limit-reached",
            message: "Session terminal limit reached",
            details: json!({ "limit": limit }),
        }
    }

    /// The wire failure document (the adapter's error frame body).
    #[must_use]
    pub fn to_value(&self) -> Value {
        json!({ "code": self.code, "message": self.message, "details": self.details })
    }
}

/// One queued stream frame (the dsh `TerminalFrame` / retention frame
/// value shape on the fr adapter-poll channel).
#[derive(Debug, Clone)]
pub struct StreamFrame {
    /// The frame document.
    pub value: Value,
    /// The serialized size the follower budget counts.
    pub bytes: usize,
}

/// One browser terminal (the dsh `BrowserTerminal` over a local PTY
/// session).
pub(crate) struct BrowserTerminal {
    /// The shared PTY session owning the process and scrollback.
    pub(crate) process: Arc<LocalPtySession>,
    /// The live metadata (title/cols/rows/state/control mutate in place).
    pub(crate) info: WebTerminalInfo,
    /// The exclusive input controller, `None` when detached.
    controller: Option<String>,
    /// The ordered follower queues (stream id → frames).
    followers: HashMap<String, VecDeque<StreamFrame>>,
    /// The follower queue byte counts.
    follower_bytes: HashMap<String, usize>,
    /// The next frame sequence (the dsh per-terminal counter).
    sequence: u64,
    /// A confined Agent shell's history file, removed once the shell ends.
    history_file: Option<String>,
    /// Whether the identity was closed or its owner disposed it.
    pub(crate) closed: bool,
}

/// Prefix sent before a raw projection baseline: reset attributes, leave
/// the alternate screen, restore cursor/mouse modes, clear scrollback and
/// screen, then home. Every raw client starts from a known state even when
/// the retained buffer was truncated.
const fn raw_reset_prefix() -> &'static str {
    "\u{1b}[0m\u{1b}[?1049l\u{1b}[?25h\u{1b}[?1000l\u{1b}[?1002l\u{1b}[?1003l\u{1b}[?1006l\u{1b}[?1015l\u{1b}[3J\u{1b}[2J\u{1b}[H"
}

impl BrowserTerminal {
    /// Whether the identity accepts input right now (the dsh `writable`:
    /// running, not closing, and this stream is the controller).
    fn writable(&self, stream: &str) -> bool {
        !self.closed && self.info.state == "running" && self.controller.as_deref() == Some(stream)
    }

    /// Refreshes the metadata state from the PTY session status.
    pub(crate) fn refresh_state(&mut self) {
        if self.info.state == "running"
            && let SessionStatus::Exited { exit_code, .. } = self.process.status()
        {
            self.info.state = "exited";
            self.info.exit_code = exit_code;
        }
    }

    /// Broadcasts one `state` frame to every follower (the dsh
    /// `broadcastState`).
    fn broadcast_state(&mut self) {
        let streams: Vec<String> = self.followers.keys().cloned().collect();
        for stream in streams {
            let writable = self.writable(&stream);
            let frame = json!({
                "type": "state",
                "info": self.info.to_value(),
                "writable": writable,
            });
            if let Some(queue) = self.followers.get_mut(&stream) {
                Self::push_frame(queue, self.follower_bytes.get_mut(&stream), frame);
            }
        }
    }

    /// Pushes one frame into one queue under the byte budget (the dsh
    /// `TerminalFollower.push`: over-budget followers fail — here the
    /// overflow drops the follower's queue and marks it closed, the
    /// stream's next poll answers the failure).
    fn push_frame(queue: &mut VecDeque<StreamFrame>, bytes: Option<&mut usize>, frame: Value) {
        let serialized = frame.to_string();
        let cost = serialized.len();
        let Some(total) = bytes else {
            return;
        };
        if *total + cost > MAX_BUFFERED_BYTES {
            queue.clear();
            *total = 0;
            let closed = json!({
                "type": "error",
                "error": {
                    "code": "terminal/unavailable",
                    "message":
                        "Terminal output consumer exceeded its buffer; reconnect to recover the current screen",
                    "details": {},
                }
            });
            queue.push_back(StreamFrame {
                value: closed,
                bytes: 0,
            });
            return;
        }
        *total += cost;
        queue.push_back(StreamFrame {
            value: frame,
            bytes: cost,
        });
    }

    /// The process termination cleanup shared by close and disposal.
    fn finish_process(&mut self) {
        self.closed = true;
        let slot = self.process.close();
        let _result = wait_close(&slot);
        if let Some(path) = self.history_file.take() {
            let _ignored = std::fs::remove_file(path);
        }
        self.controller = None;
        self.followers.clear();
        self.follower_bytes.clear();
    }
}

/// One per-session owner state (the dsh `OwnedSession`).
struct OwnedSession {
    /// The open terminals keyed by the caller identity.
    terminals: HashMap<String, Arc<Mutex<BrowserTerminal>>>,
    /// The identities closed in this Session (create refuses forever).
    closed_ids: HashSet<String>,
}

/// The browser-terminal domain (the dsh `TerminalController` owners
/// map).
pub struct BrowserTerminals {
    /// The per-session states keyed by the session id.
    owners: Mutex<HashMap<String, OwnedSession>>,
    /// The live stream generations keyed by the adapter stream id.
    streams: Mutex<HashMap<String, StreamGeneration>>,
    /// The live whole-roster watch generations keyed by the adapter
    /// stream id (the dsh `TerminalController.watch` streams).
    watch_streams: Mutex<HashMap<String, WatchGeneration>>,
}

/// One live whole-roster watch generation.
struct WatchGeneration {
    /// The session id whose retained roster is watched.
    session_id: String,
    /// The monotonic roster revision (advanced on every emitted
    /// whole-roster change).
    revision: u64,
    /// The last roster emitted to this generation.
    last: Vec<Value>,
    /// Whether the terminal domain was disposed (the poll closes).
    closed: bool,
}

/// One live stream generation.
struct StreamGeneration {
    /// The session id (the registry owner key).
    session_id: String,
    /// The terminal identity.
    terminal_id: String,
    /// The input sequence the attach generation expects next (`None`
    /// for retain generations; the dsh per-attachment counter).
    input_sequence: Option<u64>,
    /// The pending input commands the uplink deposited (the write /
    /// resize queue; drained per poll).
    pending_input: Vec<Value>,
    /// The bytes the pending input occupies (the inbox budget).
    pending_input_bytes: usize,
    /// Whether the generation ended (terminal gone or owner disposed).
    finished: bool,
    /// The frames the poll has drained but not yet delivered (the
    /// broadcast queue's handoff; the dsh follower read's own buffer).
    queued: Option<Vec<Value>>,
    /// Whether this stream's attach projection carries raw ANSI output.
    raw_projection: bool,
    /// This stream's raw-transcript byte watermark (the increment source
    /// when [`Self::raw_projection`] is on).
    observed_raw: u64,
    /// This stream's last delivered plain-screen text (the diff source
    /// and resync anchor when scrollback rotates).
    observed_plain: String,
}

impl std::fmt::Debug for BrowserTerminals {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserTerminals").finish_non_exhaustive()
    }
}

/// One spawned browser PTY session with the panel terminal defaults.
const fn session_config(rows: u16, cols: u16, max_read_bytes: usize) -> SessionConfig {
    SessionConfig {
        shell_dialect: ShellDialect::Bash,
        shell_path: String::new(),
        shell_args: Vec::new(),
        rows,
        cols,
        scrollback_lines: SCROLLBACK_ROWS,
        scrollback_max_bytes: MAX_BUFFERED_BYTES,
        max_read_bytes,
        poll_interval_ms: 50,
        exact_probe_after_ms: 150,
        idle_silence_ms: 3000,
        handoff_grace_ms: 500,
        prompt_tail_grace_ms: 0,
        timeout_ms: 30_000,
        dispose_grace_ms: DISPOSE_GRACE_MS_U64,
    }
}

/// Spawns one browser-terminal PTY session.
fn spawn_browser_process(
    argv: Vec<String>,
    cwd: String,
    env: Vec<(String, String)>,
    rows: u16,
    cols: u16,
    max_read_bytes: usize,
) -> Result<Arc<LocalPtySession>, String> {
    let terminal = spawn_terminal(
        &TerminalSpawnSpec {
            argv,
            cwd: Some(cwd),
            env,
            rows,
            cols,
            grace_ms: DISPOSE_GRACE_MS,
        },
        Arc::new(crate::inspect::ProcFs),
    )?;
    Ok(LocalPtySession::new(
        Arc::new(terminal),
        session_config(rows, cols, max_read_bytes),
    ))
}

/// Builds the user terminal child environment (the scrubbed parent base
/// plus the terminal brand and TERM).
fn user_environment(session_id: &str) -> Vec<(String, String)> {
    let mut env = crate::subprocess::scrubbed_parent_env();
    let term = env
        .get("TERM")
        .filter(|value| !value.is_empty() && value.as_str() != "dumb")
        .cloned()
        .unwrap_or_else(|| "xterm-256color".to_owned());
    env.insert("TERM".to_owned(), term);
    env.insert("FR_SESSION_ID".to_owned(), session_id.to_owned());
    env.into_iter().collect()
}

impl BrowserTerminals {
    /// Assembles the domain.
    #[must_use]
    pub fn new() -> Self {
        Self {
            owners: Mutex::new(HashMap::new()),
            streams: Mutex::new(HashMap::new()),
            watch_streams: Mutex::new(HashMap::new()),
        }
    }

    /// Reads the committed directory without filesystem validation (the
    /// dsh `environment` cwd arm).
    #[must_use]
    pub fn environment(cwd: &str) -> TerminalEnvironment {
        TerminalEnvironment {
            cwd: cwd.to_owned(),
        }
    }

    /// One terminal lookup shared by the browser operations.
    fn terminal(&self, session_id: &str, identity: &str) -> Option<Arc<Mutex<BrowserTerminal>>> {
        let owners = crate::recover(&self.owners);
        owners
            .get(session_id)
            .and_then(|owner| owner.terminals.get(identity).map(Arc::clone))
    }

    /// The Session's terminals in publication-stable (id) order.
    fn session_terminals(&self, session_id: &str) -> Vec<Arc<Mutex<BrowserTerminal>>> {
        let mut rows: Vec<Arc<Mutex<BrowserTerminal>>> = {
            let owners = crate::recover(&self.owners);
            owners
                .get(session_id)
                .map(|owner| owner.terminals.values().cloned().collect())
                .unwrap_or_default()
        };
        rows.sort_by_key(|terminal| crate::recover(terminal).info.id.clone());
        rows
    }

    /// Lists the retained terminals without resolving or activating an
    /// agent (the dsh `list`).
    #[must_use]
    pub fn list(&self, session_id: &str) -> Vec<Value> {
        self.session_terminals(session_id)
            .into_iter()
            .map(|terminal| {
                let mut terminal = crate::recover(&terminal);
                terminal.refresh_state();
                terminal.info.to_value()
            })
            .collect()
    }

    /// Opens one whole-roster watch generation (the dsh
    /// `TerminalController.watch` stream): the opening value is the
    /// current retained roster and the generation is seeded with it so
    /// the first poll emits only changes.
    #[must_use]
    pub fn watch_open(&self, session_id: &str) -> Value {
        let roster = self.list(session_id);
        let stream_id = format!("term-watch-{}", uuid::Uuid::new_v4());
        let generation = WatchGeneration {
            session_id: session_id.to_owned(),
            revision: 1,
            last: roster.clone(),
            closed: false,
        };
        crate::recover(&self.watch_streams).insert(stream_id.clone(), generation);
        json!({ "streamId": stream_id, "open": roster })
    }

    /// Polls one watch generation (the dsh whole-roster stream face):
    /// returns one whole roster value when the retained set or any
    /// published terminal state changed since the last emitted roster.
    ///
    /// # Errors
    ///
    /// The stream bookkeeping refusal (an unknown generation).
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the watch-stream lock is the atomic roster/revision bookkeeping boundary"
    )]
    pub fn watch_poll(
        &self,
        stream_id: &str,
        cursor: u64,
    ) -> Result<(Vec<Value>, u64, bool), String> {
        let session_id = {
            let streams = crate::recover(&self.watch_streams);
            let Some(generation) = streams.get(stream_id) else {
                return Err(format!("terminal stream {stream_id} is not open"));
            };
            if generation.closed {
                drop(streams);
                crate::recover(&self.watch_streams).remove(stream_id);
                return Ok((Vec::new(), cursor, true));
            }
            generation.session_id.clone()
        };
        let roster = self.list(&session_id);
        let mut streams = crate::recover(&self.watch_streams);
        let Some(generation) = streams.get_mut(stream_id) else {
            return Ok((Vec::new(), cursor, true));
        };
        if generation.closed {
            streams.remove(stream_id);
            return Ok((Vec::new(), cursor, true));
        }
        if generation.last != roster {
            generation.last.clone_from(&roster);
            generation.revision += 1;
            let next = generation.revision.max(cursor);
            return Ok((vec![Value::Array(roster)], next, false));
        }
        Ok((Vec::new(), generation.revision.max(cursor), false))
    }

    /// Reads one terminal's rendered screen page without taking control
    /// (the dsh `TerminalController.readScreen`).
    ///
    /// # Errors
    ///
    /// The `terminal/unavailable` refusal when the terminal is absent or
    /// its session cannot be read.
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the terminal lock is the atomic metadata/screen snapshot boundary (the dsh event-loop equivalence)"
    )]
    pub fn read_screen(
        &self,
        session_id: &str,
        identity: &str,
        offset: Option<usize>,
        count: Option<usize>,
        max_bytes: Option<usize>,
    ) -> Result<ReadPage, BrowserFailure> {
        let Some(terminal) = self.terminal(session_id, identity) else {
            return Err(BrowserFailure::unavailable("No such terminal"));
        };
        let terminal = crate::recover(&terminal);
        if terminal.closed {
            return Err(BrowserFailure::unavailable(
                "Terminal was closed in this Session",
            ));
        }
        max_bytes
            .map_or_else(
                || terminal.process.read(offset, count),
                |bound| terminal.process.read_bounded(offset, count, bound),
            )
            .map_err(|_failure| BrowserFailure::unavailable("Terminal is not readable"))
    }

    /// Inspects whether one terminal's shell is busy (`idle` / `busy` /
    /// `unknown`; the dsh `TerminalController.inspectActivity`).
    #[must_use]
    pub fn inspect_activity(&self, session_id: &str, identity: &str) -> &'static str {
        let Some(terminal) = self.terminal(session_id, identity) else {
            return "unknown";
        };
        let mut terminal = crate::recover(&terminal);
        terminal.refresh_state();
        if terminal.closed || terminal.info.state != "running" {
            return "unknown";
        }
        let pid = i64::from(terminal.process.pid());
        match terminal.process.inspect_foreground() {
            Ok(Some(foreground)) if foreground.process_group_id == pid => "idle",
            Ok(Some(_)) => "busy",
            Ok(None) | Err(_) => "unknown",
        }
    }

    /// Allocates one user shell for a caller-generated identity (the
    /// dsh `create` validation-and-spawn sequence).
    ///
    /// # Errors
    ///
    /// The value-shaped refusals (`BrowserFailure`) and the spawn
    /// failure projected onto the same shape.
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the owners lock is the atomic admission/snapshot boundary (the dsh event-loop equivalence)"
    )]
    #[expect(
        clippy::too_many_lines,
        reason = "the dsh create validation-and-spawn sequence stays one ordered arm"
    )]
    pub fn create(
        &self,
        session_id: &str,
        request: &Value,
        cwd: &str,
    ) -> Result<Value, BrowserFailure> {
        let identity = request
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if identity.is_empty()
            || identity.len() > 128
            || !identity
                .chars()
                .all(|ch| ch.is_alphanumeric() || ch == '_' || ch == '-')
        {
            return Err(BrowserFailure::unavailable("Invalid terminal identity"));
        }
        let cols = request.get("cols").and_then(Value::as_u64);
        let rows = request.get("rows").and_then(Value::as_u64);
        let (Some(cols), Some(rows)) = (cols, rows) else {
            return Err(Self::dimensions_failure());
        };
        let (Ok(cols), Ok(rows)) = (u16::try_from(cols), u16::try_from(rows)) else {
            return Err(Self::dimensions_failure());
        };
        if !(MIN_COLS..=MAX_COLS).contains(&cols) || !(MIN_ROWS..=MAX_ROWS).contains(&rows) {
            return Err(Self::dimensions_failure());
        }
        let shell_path = request
            .get("shellPath")
            .and_then(Value::as_str)
            .map(str::to_owned);
        {
            let mut owners = crate::recover(&self.owners);
            let owner = owners
                .entry(session_id.to_owned())
                .or_insert_with(|| OwnedSession {
                    terminals: HashMap::new(),
                    closed_ids: HashSet::new(),
                });
            if owner.closed_ids.contains(&identity) {
                return Err(BrowserFailure::unavailable(
                    "Terminal was closed in this Session",
                ));
            }
            if let Some(terminal) = owner.terminals.get(&identity) {
                let mut terminal = crate::recover(terminal);
                terminal.refresh_state();
                return Ok(terminal.info.to_value());
            }
            if owner.terminals.len() >= MAX_TERMINALS {
                return Err(BrowserFailure::limit_reached(MAX_TERMINALS));
            }
        }
        let shell = match shell_path.as_deref() {
            Some(path) => discover_shells(&["zsh", "bash", "fish", "pwsh", "powershell", "cmd"])
                .into_iter()
                .find(|shell| shell.path == path)
                .ok_or_else(Self::shell_missing)?,
            None => default_shell_profile().map_err(|_cause| Self::shell_missing())?,
        };
        let mut argv = vec![shell.path.clone()];
        argv.extend(shell.args.iter().cloned());
        let process = spawn_browser_process(
            argv,
            cwd.to_owned(),
            user_environment(session_id),
            rows,
            cols,
            USER_MAX_READ_BYTES,
        )
        .map_err(|cause| BrowserFailure {
            code: "terminal/unavailable",
            message: "the terminal spawn failed in this execution environment",
            details: json!({ "cause": cause }),
        })?;
        let terminal = Arc::new(Mutex::new(BrowserTerminal {
            process,
            info: WebTerminalInfo {
                id: identity.clone(),
                title: shell.name.clone(),
                shell,
                cwd: cwd.to_owned(),
                cols,
                rows,
                state: "running",
                exit_code: None,
                error: None,
                origin: "user",
                control: "user",
                agent_released: false,
                sandbox_mode: None,
            },
            controller: None,
            followers: HashMap::new(),
            follower_bytes: HashMap::new(),
            sequence: 0,
            history_file: None,
            closed: false,
        }));
        let info = crate::recover(&terminal).info.to_value();
        {
            let mut owners = crate::recover(&self.owners);
            let Some(owner) = owners.get_mut(session_id) else {
                return Ok(info);
            };
            if owner.closed_ids.contains(&identity) {
                let mut terminal = crate::recover(&terminal);
                terminal.finish_process();
                return Err(BrowserFailure::unavailable(
                    "Terminal was closed in this Session",
                ));
            }
            if owner.terminals.len() >= MAX_TERMINALS {
                let mut terminal = crate::recover(&terminal);
                terminal.finish_process();
                return Err(BrowserFailure::limit_reached(MAX_TERMINALS));
            }
            owner.terminals.insert(identity, terminal);
        }
        Ok(info)
    }

    fn dimensions_failure() -> BrowserFailure {
        BrowserFailure {
            code: "terminal/unavailable",
            message: "Terminal dimensions exceed the configured limits",
            details: json!({}),
        }
    }

    fn shell_missing() -> BrowserFailure {
        BrowserFailure {
            code: "terminal/unavailable",
            message: "Selected shell is not available in this execution environment",
            details: json!({}),
        }
    }

    /// Opens one retain generation (the dsh `retain` validation arm).
    ///
    /// # Errors
    ///
    /// The unavailable shape when the identity is missing or closed.
    pub fn retain_open(&self, session_id: &str, identity: &str) -> Result<Value, BrowserFailure> {
        let Some(terminal) = self.terminal(session_id, identity) else {
            return Err(BrowserFailure::unavailable(
                "Terminal is closing or unavailable",
            ));
        };
        let closed = {
            let mut terminal = crate::recover(&terminal);
            terminal.refresh_state();
            terminal.closed
        };
        let closed_id = {
            let owners = crate::recover(&self.owners);
            owners
                .get(session_id)
                .is_some_and(|owner| owner.closed_ids.contains(identity))
        };
        if closed || closed_id {
            return Err(BrowserFailure::unavailable(
                "Terminal is closing or unavailable",
            ));
        }
        let stream_id = format!("term-retain-{}", uuid::Uuid::new_v4());
        let generation = StreamGeneration {
            session_id: session_id.to_owned(),
            terminal_id: identity.to_owned(),
            input_sequence: None,
            pending_input: Vec::new(),
            pending_input_bytes: 0,
            finished: false,
            queued: None,
            raw_projection: false,
            observed_raw: 0,
            observed_plain: String::new(),
        };
        crate::recover(&self.streams).insert(stream_id.clone(), generation);
        let frame = json!({ "type": "retained" });
        Ok(json!({ "streamId": stream_id, "open": frame }))
    }

    /// Opens one attach generation with exclusive input control (the
    /// dsh `attach` baseline arm).
    ///
    /// # Errors
    ///
    /// The unavailable shape when the identity is missing or closed.
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the terminal lock is the atomic snapshot/controller boundary (the dsh event-loop equivalence)"
    )]
    pub fn attach_open(
        &self,
        session_id: &str,
        identity: &str,
        raw_projection: bool,
    ) -> Result<Value, BrowserFailure> {
        let Some(terminal) = self.terminal(session_id, identity) else {
            return Err(BrowserFailure::unavailable(
                "Terminal no longer exists in this Session",
            ));
        };
        let closed_id = {
            let owners = crate::recover(&self.owners);
            owners
                .get(session_id)
                .is_some_and(|owner| owner.closed_ids.contains(identity))
        };
        if closed_id {
            return Err(BrowserFailure::unavailable(
                "Terminal was closed in this Session",
            ));
        }
        let mut terminal = crate::recover(&terminal);
        if terminal.closed {
            return Err(BrowserFailure::unavailable(
                "Terminal was closed in this Session",
            ));
        }
        terminal.refresh_state();
        let stream_id = format!("term-attach-{}", uuid::Uuid::new_v4());
        terminal.sequence += 1;
        let snapshot_sequence = terminal.sequence;
        let (screen, observed_plain, observed_raw, used_raw) = if raw_projection {
            let (raw, total) = terminal.process.raw_snapshot();
            (
                format!("{}{raw}", raw_reset_prefix()),
                String::new(),
                total,
                true,
            )
        } else {
            let page = terminal
                .process
                .read(Some(0), Some(SCROLLBACK_ROWS))
                .map_err(|failure| BrowserFailure {
                    code: "terminal/unavailable",
                    message: "the terminal session could not be read in this execution environment",
                    details: json!({ "cause": failure }),
                })?;
            let observed = page.text.clone();
            (page.text, observed, 0, false)
        };
        terminal.controller = Some(stream_id.clone());
        let writable = terminal.writable(&stream_id);
        let snapshot = json!({
            "type": "snapshot",
            "sequence": snapshot_sequence,
            "screen": screen,
            "info": terminal.info.to_value(),
            "writable": writable,
        });
        terminal
            .followers
            .insert(stream_id.clone(), VecDeque::new());
        terminal.follower_bytes.insert(stream_id.clone(), 0);
        let generation = StreamGeneration {
            session_id: session_id.to_owned(),
            terminal_id: identity.to_owned(),
            input_sequence: Some(1),
            pending_input: Vec::new(),
            pending_input_bytes: 0,
            finished: false,
            queued: None,
            raw_projection: used_raw,
            observed_raw,
            observed_plain,
        };
        crate::recover(&self.streams).insert(stream_id.clone(), generation);
        Ok(json!({ "streamId": stream_id, "open": snapshot }))
    }

    /// Deposits one uplink input command onto the attach generation's
    /// queue (the gateway's `UPLINK` face).
    ///
    /// # Errors
    ///
    /// The budget refusal (the stream fails closed).
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the streams lock is the atomic inbox budget boundary"
    )]
    pub fn deposit_input(&self, stream_id: &str, item: &Value) -> Result<(), String> {
        let serialized = item.to_string();
        let mut streams = crate::recover(&self.streams);
        let Some(generation) = streams.get_mut(stream_id) else {
            return Err(format!("terminal stream {stream_id} is not open"));
        };
        if generation.pending_input_bytes + serialized.len() > MAX_BUFFERED_BYTES {
            return Err(format!(
                "terminal stream {stream_id} exceeded the {MAX_BUFFERED_BYTES}-byte input budget"
            ));
        }
        generation.pending_input_bytes += serialized.len();
        generation.pending_input.push(item.clone());
        Ok(())
    }

    /// Drains one retain generation (the poll face): the hold rides the
    /// generation's own lifetime, and the stream ends when the terminal
    /// is gone (closed or the session disposed).
    ///
    /// # Errors
    ///
    /// The stream bookkeeping refusal (an unknown generation).
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the two short lock sections keep the dsh generation bookkeeping atomic"
    )]
    pub fn retain_poll(
        &self,
        stream_id: &str,
        cursor: u64,
    ) -> Result<(Vec<Value>, u64, bool), String> {
        let (session_id, identity) = {
            let mut streams = crate::recover(&self.streams);
            let Some(generation) = streams.get_mut(stream_id) else {
                return Err(format!("terminal stream {stream_id} is not open"));
            };
            if generation.finished {
                streams.remove(stream_id);
                return Ok((Vec::new(), cursor, true));
            }
            (
                generation.session_id.clone(),
                generation.terminal_id.clone(),
            )
        };
        let alive = self.terminal(&session_id, &identity).is_some();
        if alive {
            Ok((Vec::new(), cursor, false))
        } else {
            let mut streams = crate::recover(&self.streams);
            if let Some(generation) = streams.get_mut(stream_id) {
                generation.finished = true;
            }
            streams.remove(stream_id);
            Ok((Vec::new(), cursor, true))
        }
    }

    /// Drains one attach generation (the poll face): the pending input
    /// commands run first (write → ack, resize → PTY + metadata +
    /// state broadcast), then the scrollback diff appends `output`
    /// frames, and an exited process appends the final `state` before
    /// the generation closes.
    ///
    /// # Errors
    ///
    /// The stream bookkeeping refusal (an unknown generation).
    #[expect(
        clippy::too_many_lines,
        reason = "the ordered drain mirrors the dsh generator arm-for-arm (input acks, output diff, exit projection); splitting it would reorder the frame sequence"
    )]
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the terminal/stream locks are the ordered atomic drain boundary (the dsh generator equivalence)"
    )]
    pub fn attach_poll(
        &self,
        stream_id: &str,
        cursor: u64,
    ) -> Result<(Vec<Value>, u64, bool), String> {
        let (
            snapshot_input,
            mut frames,
            session_id,
            identity,
            raw_projection,
            observed_raw,
            observed_plain,
            mut input_sequence,
        ) = {
            let mut streams = crate::recover(&self.streams);
            let Some(generation) = streams.get_mut(stream_id) else {
                return Err(format!("terminal stream {stream_id} is not open"));
            };
            if generation.finished {
                streams.remove(stream_id);
                return Ok((Vec::new(), cursor, true));
            }
            let input = std::mem::take(&mut generation.pending_input);
            generation.pending_input_bytes = 0;
            let queued = generation.queued.take().unwrap_or_default();
            (
                input,
                queued,
                generation.session_id.clone(),
                generation.terminal_id.clone(),
                generation.raw_projection,
                generation.observed_raw,
                generation.observed_plain.clone(),
                generation.input_sequence,
            )
        };
        let Some(terminal) = self.terminal(&session_id, &identity) else {
            crate::recover(&self.streams).remove(stream_id);
            return Ok((frames, cursor, true));
        };
        let mut terminal = crate::recover(&terminal);
        let mut finished = terminal.closed;
        let mut next_observed_raw = observed_raw;
        let mut next_observed_plain = observed_plain;
        terminal.refresh_state();
        let is_controller = terminal.controller.as_deref() == Some(stream_id);
        let mut expected = input_sequence.unwrap_or(1);
        for command in snapshot_input {
            let kind = command.get("type").and_then(Value::as_str).unwrap_or("");
            let sequence = command.get("sequence").and_then(Value::as_u64);
            if sequence != Some(expected) {
                frames.push(json!({
                    "type": "error",
                    "error": {
                        "code": "terminal/unavailable",
                        "message": format!(
                            "Terminal input sequence has a gap (expected {expected}, got {sequence:?})"
                        ),
                        "details": {},
                    }
                }));
                finished = true;
                break;
            }
            let ack_sequence = expected;
            let Some(next) = expected.checked_add(1) else {
                frames.push(json!({
                    "type": "error",
                    "error": {
                        "code": "terminal/unavailable",
                        "message": "Terminal input sequence exhausted",
                        "details": {},
                    }
                }));
                finished = true;
                break;
            };
            input_sequence = Some(next);
            expected = next;
            if !is_controller {
                frames.push(json!({
                    "type": "ack",
                    "sequence": ack_sequence,
                    "refusal": "read-only",
                }));
                continue;
            }
            match kind {
                "write" => {
                    let data = command.get("data").and_then(Value::as_str).unwrap_or("");
                    if data.len() > MAX_INPUT_BYTES {
                        frames.push(json!({
                            "type": "ack",
                            "sequence": ack_sequence,
                            "refusal": "read-only",
                        }));
                        continue;
                    }
                    if command.get("typed").and_then(Value::as_bool) == Some(true)
                        && terminal.info.control == "agent"
                    {
                        terminal.info.control = "user";
                        terminal.broadcast_state();
                    }
                    if terminal.closed || terminal.info.state != "running" {
                        frames.push(json!({
                            "type": "ack",
                            "sequence": ack_sequence,
                            "refusal": "not-running",
                        }));
                        continue;
                    }
                    match terminal.process.write_interactive_input(data) {
                        Ok(()) => frames.push(json!({
                            "type": "ack",
                            "sequence": ack_sequence,
                        })),
                        Err(_) => frames.push(json!({
                            "type": "ack",
                            "sequence": ack_sequence,
                            "refusal": "not-running",
                        })),
                    }
                }
                "resize" => {
                    let cols = command.get("cols").and_then(Value::as_u64);
                    let rows = command.get("rows").and_then(Value::as_u64);
                    let within = matches!((cols, rows), (Some(c), Some(r))
                        if (u64::from(MIN_COLS)..=u64::from(MAX_COLS)).contains(&c)
                            && (u64::from(MIN_ROWS)..=u64::from(MAX_ROWS)).contains(&r));
                    if !within {
                        frames.push(json!({
                            "type": "ack",
                            "sequence": ack_sequence,
                            "refusal": "read-only",
                        }));
                        continue;
                    }
                    let cols = u16::try_from(cols.unwrap_or(0));
                    let rows = u16::try_from(rows.unwrap_or(0));
                    if let (Ok(cols), Ok(rows)) = (cols, rows)
                        && terminal.process.resize(cols, rows).is_ok()
                    {
                        terminal.info.cols = cols;
                        terminal.info.rows = rows;
                        terminal.broadcast_state();
                        frames.push(json!({ "type": "ack", "sequence": ack_sequence }));
                        continue;
                    }
                    frames.push(json!({
                        "type": "ack",
                        "sequence": ack_sequence,
                        "refusal": "not-running",
                    }));
                }
                _ => frames.push(json!({
                    "type": "ack",
                    "sequence": ack_sequence,
                    "refusal": "read-only",
                })),
            }
        }
        if !finished {
            if raw_projection {
                let (fresh, total, truncated) = terminal.process.raw_since(observed_raw);
                if total != observed_raw {
                    next_observed_raw = total;
                    if !fresh.is_empty() {
                        let data = if truncated {
                            format!("{}{fresh}", raw_reset_prefix())
                        } else {
                            fresh
                        };
                        terminal.sequence += 1;
                        frames.push(json!({
                            "type": "output",
                            "sequence": terminal.sequence,
                            "data": data,
                        }));
                    }
                }
            } else {
                let page = terminal.process.read(Some(0), Some(SCROLLBACK_ROWS))?;
                if page.text != next_observed_plain {
                    let fresh = page
                        .text
                        .strip_prefix(next_observed_plain.as_str())
                        .map_or_else(|| page.text.clone(), str::to_owned);
                    next_observed_plain = page.text;
                    if !fresh.is_empty() {
                        terminal.sequence += 1;
                        frames.push(json!({
                            "type": "output",
                            "sequence": terminal.sequence,
                            "data": fresh,
                        }));
                    }
                }
            }
            let status = terminal.process.status();
            if terminal.info.state == "running"
                && let SessionStatus::Exited { exit_code, .. } = status
            {
                terminal.info.state = "exited";
                terminal.info.exit_code = exit_code;
                terminal.sequence += 1;
                frames.push(json!({
                    "type": "state",
                    "info": terminal.info.to_value(),
                    "writable": false,
                }));
                if terminal.controller.as_deref() == Some(stream_id) {
                    terminal.controller = None;
                }
                finished = true;
            }
        }
        if let Some(pending) = terminal.followers.remove(stream_id) {
            frames.extend(pending.into_iter().map(|frame| frame.value));
            terminal.follower_bytes.remove(stream_id);
        }
        let committed_cursor = cursor + frames.len() as u64;
        let mut streams = crate::recover(&self.streams);
        if let Some(generation) = streams.get_mut(stream_id) {
            generation.input_sequence = input_sequence;
            generation.finished = finished;
            generation.observed_raw = next_observed_raw;
            generation.observed_plain = next_observed_plain;
            if finished {
                streams.remove(stream_id);
            }
        }
        Ok((frames, committed_cursor, finished))
    }

    /// Renames one terminal (the dsh `rename` validation verbatim).
    ///
    /// # Errors
    ///
    /// The title-refusal shape.
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the terminal lock is the atomic rename/broadcast boundary"
    )]
    pub fn rename(
        &self,
        session_id: &str,
        identity: &str,
        title: &str,
    ) -> Result<(), BrowserFailure> {
        if !terminal_title_allowed(title) {
            return Err(BrowserFailure {
                code: "terminal/unavailable",
                message: "Terminal title must contain 1\u{2013}120 characters",
                details: json!({}),
            });
        }
        let trimmed = title.trim();
        let Some(terminal) = self.terminal(session_id, identity) else {
            return Err(BrowserFailure::unavailable(
                "Terminal no longer exists in this Session",
            ));
        };
        let mut terminal = crate::recover(&terminal);
        if terminal.closed {
            return Err(BrowserFailure::unavailable(
                "Terminal was closed in this Session",
            ));
        }
        trimmed.clone_into(&mut terminal.info.title);
        terminal.broadcast_state();
        Ok(())
    }

    /// Closes one identity permanently (the dsh `close`; repeated closes
    /// succeed).
    #[must_use]
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the owners/terminal locks are the atomic close/cleanup boundary"
    )]
    pub fn close(&self, session_id: &str, identity: &str) -> bool {
        let terminal = {
            let mut owners = crate::recover(&self.owners);
            let Some(owner) = owners.get_mut(session_id) else {
                return true;
            };
            owner.closed_ids.insert(identity.to_owned());
            owner.terminals.remove(identity)
        };
        let Some(terminal) = terminal else {
            return true;
        };
        {
            let mut streams = crate::recover(&self.streams);
            streams.retain(|_, generation| {
                !(generation.session_id == session_id && generation.terminal_id == identity)
            });
        }
        let mut terminal = crate::recover(&terminal);
        terminal.finish_process();
        true
    }

    /// Drops one session's whole domain (the `session/disposed` sweep).
    pub fn dispose_session(&self, session_id: &str) {
        let terminals: Vec<Arc<Mutex<BrowserTerminal>>> = {
            let mut owners = crate::recover(&self.owners);
            owners
                .remove(session_id)
                .map(|owner| owner.terminals.into_values().collect())
                .unwrap_or_default()
        };
        {
            let mut streams = crate::recover(&self.streams);
            streams.retain(|_, generation| generation.session_id != session_id);
        }
        for terminal in terminals {
            let mut terminal = crate::recover(&terminal);
            terminal.finish_process();
        }
    }

    /// Drops every session's terminal domain (the plugin-teardown sweep
    /// the dsh `terminal-controller.processes` effect performs): closes
    /// every retained user and Agent sidebar shell and clears the stream
    /// generations.
    pub fn dispose_all(&self) {
        let terminals: Vec<Arc<Mutex<BrowserTerminal>>> = {
            let mut owners = crate::recover(&self.owners);
            owners
                .drain()
                .flat_map(|(_, owner)| owner.terminals.into_values())
                .collect()
        };
        crate::recover(&self.streams).clear();
        for generation in crate::recover(&self.watch_streams).values_mut() {
            generation.closed = true;
        }
        for terminal in terminals {
            let mut terminal = crate::recover(&terminal);
            if !terminal.closed {
                terminal.finish_process();
            }
        }
    }

    /// The current instant (the monotonic watermark space's clock; the
    /// domain carries no timer, this stays for the poll cadence pins).
    #[must_use]
    pub fn now() -> Instant {
        Instant::now()
    }
}

impl Default for BrowserTerminals {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests;
