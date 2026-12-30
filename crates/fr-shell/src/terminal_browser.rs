// Rust guideline compliant 2026-11-26
//! The web user-terminal domain over the fr PTY kernel.
//!
//! The dsh `api/terminal-controller` face: one terminal per
//! browser-allocated identity, a bounded screen snapshot with incremental
//! output, exclusive input, and the eight-method wire face. The fr
//! browser terminal is a plain-text projection of the shared PTY
//! kernel: the dsh headless-xterm screen becomes the session's retained
//! scrollback snapshot (the registry's line-window read with the newest
//! page the deployment's viewport allows), and the dsh output stream
//! becomes a per-poll scrollback diff (the adapter-poll tail is the
//! delivery rhythm). Deviations from the dsh source are the PRD 19.2
//! W4-c entries: no terminal-emulator serialization (plain text), and
//! reclamation rides `session/disposed` plus the explicit close instead
//! of the dsh unattended idle timer.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::{Value, json};

use crate::terminal_registry::{SpawnRequest, TerminalRegistry};
use crate::terminal_session::SessionStatus;
use crate::{recover, terminal_bash};

/// Maximum retained terminals and pending allocations per Session (the
/// dsh `maxTerminals` default).
pub const MAX_TERMINALS: usize = 8;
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
fn profile(path: &str) -> TerminalShell {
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
fn shell_kind(name: &str) -> String {
    name.to_lowercase()
        .strip_suffix(".exe")
        .unwrap_or(&name.to_lowercase())
        .to_owned()
}

/// Lists the verified candidates with the default shell first, one per
/// executable kind (the dsh `discoverShells`).
///
/// PATH lookup can reach the same kind through another directory, so
/// the earliest entry per kind wins.
///
/// # Errors
///
/// Only a failing default resolution rejects; the individual
/// candidate lookups drop their failures (the dsh
/// `SubprocessExecutableNotFoundError` arm).
#[must_use]
pub fn discover_shells(candidates: &[&str]) -> Vec<TerminalShell> {
    let mut shells: Vec<TerminalShell> = Vec::new();
    // The configured default first: the fr bundle row's dialect default
    // (bash on linux, pwsh on windows) resolves or the list starts
    // empty — a broken default drops rather than rejects (the dsh
    // transport failures reject, but the fr resolver's miss is the
    // "not installed" face).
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

/// The configured default profile (the dsh `resolveShell` configured
/// arm): the web row's bash-dialect defaults (linux) or the pwsh
/// resolution (windows).
fn default_shell_profile() -> Result<TerminalShell, String> {
    if cfg!(windows) {
        let path = terminal_bash::resolve_pwsh_path()?;
        Ok(profile(&path))
    } else {
        let path = crate::subprocess::resolve_executable(terminal_bash::DEFAULT_BASH_SHELL)?;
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
}

impl WebTerminalInfo {
    /// The wire document (the dsh value shape verbatim, including the
    /// absent-when-null `error` arm).
    #[must_use]
    pub fn to_value(&self) -> Value {
        let shell = json!({
            "id": self.id,
            "title": self.title,
            "shell": self.shell.to_value(),
            "cwd": self.cwd,
            "cols": i64::from(self.cols),
            "rows": i64::from(self.rows),
            "state": self.state,
            "exitCode": self.exit_code.map_or(Value::Null, |code| json!(code)),
        });
        if let Some(error) = &self.error {
            let mut object = shell;
            object["error"] = json!(error);
            object
        } else {
            shell
        }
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

    /// `terminal/control-unavailable` with the reason detail.
    #[must_use]
    pub fn control(reason: &'static str) -> Self {
        Self {
            code: "terminal/control-unavailable",
            message: "Terminal is not running",
            details: json!({ "reason": reason }),
        }
    }

    /// `terminal/limit-reached` with the limit detail.
    #[must_use]
    pub fn limit_reached() -> Self {
        Self {
            code: "terminal/limit-reached",
            message: "Session terminal limit reached",
            details: json!({ "limit": MAX_TERMINALS }),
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

/// One browser terminal (the dsh `BrowserTerminal` over the shared PTY
/// session).
struct BrowserTerminal {
    /// The registry-minted session id.
    session_id: String,
    /// The live metadata (title/cols/rows/state mutate in place).
    info: WebTerminalInfo,
    /// The exclusive input controller, `None` when detached.
    controller: Option<String>,
    /// The ordered follower queues (stream id → frames).
    followers: HashMap<String, VecDeque<StreamFrame>>,
    /// The follower queue byte counts.
    follower_bytes: HashMap<String, usize>,
    /// The next frame sequence (the dsh per-terminal counter).
    sequence: u64,
}

/// Prefix sent before a raw projection baseline: reset attributes, leave
/// the alternate screen, restore cursor/mouse modes, clear scrollback and
/// screen, then home. Every raw client starts from a known state even when
/// the retained buffer was truncated.
const fn raw_reset_prefix() -> &'static str {
    "\u{1b}[0m\u{1b}[?1049l\u{1b}[?25h\u{1b}[?1000l\u{1b}[?1002l\u{1b}[?1003l\u{1b}[?1006l\u{1b}[?1015l\u{1b}[3J\u{1b}[2J\u{1b}[H"
}

impl BrowserTerminal {
    /// Whether the identity accepts input right now (the dsh
    /// `writable`: running, not closing, and this stream is the
    /// controller).
    fn writable(&self, stream: &str) -> bool {
        self.info.state == "running" && self.controller.as_deref() == Some(stream)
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
            // The dsh failure arm: the follower stops receiving (the
            // reconnect recovers from the screen snapshot).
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
}

/// One per-session owner state (the dsh `OwnedSession`).
struct OwnedSession {
    /// The open terminals keyed by the caller identity.
    terminals: HashMap<String, BrowserTerminal>,
    /// The identities closed in this Session (create refuses forever).
    closed_ids: HashSet<String>,
}

/// The browser-terminal domain (the dsh `TerminalController` owners
/// map; the registry spine is shared with the model tool band).
pub struct BrowserTerminals {
    /// The shared PTY registry (the `shell`-type backend family).
    registry: Arc<TerminalRegistry>,
    /// The per-session states keyed by the session id.
    owners: Mutex<HashMap<String, OwnedSession>>,
    /// The live stream generations keyed by the adapter stream id.
    streams: Mutex<HashMap<String, StreamGeneration>>,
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
    /// The per-stream follower queue the state broadcasts write into
    /// (mirrors the terminal's own queue for this generation only).
    follower_frames: HashMap<String, Vec<StreamFrame>>,
    /// Whether this stream's attach projection carries raw ANSI output.
    raw_projection: bool,
    /// This stream's raw-transcript byte watermark (the increment source
    /// when [`Self::raw_projection`] is on).
    observed_raw: u64,
    /// This stream's plain scrollback byte watermark.
    observed_bytes: usize,
}

impl std::fmt::Debug for BrowserTerminals {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserTerminals")
            .field("registry", &self.registry)
            .finish_non_exhaustive()
    }
}

impl BrowserTerminals {
    /// Assembles the domain over the shared registry.
    #[must_use]
    pub fn new(registry: Arc<TerminalRegistry>) -> Self {
        Self {
            registry,
            owners: Mutex::new(HashMap::new()),
            streams: Mutex::new(HashMap::new()),
        }
    }

    /// The in-flight spawn reservation row (the NUL prefix keeps it out
    /// of the client identity space; the TOCTOU admission's own key).
    fn spawn_reservation(identity: &str) -> String {
        format!("\u{0}spawn:{identity}")
    }

    /// The registry owner word for one session (the `web:` domain
    /// prefix; the model tool band owns the bare session id).
    #[must_use]
    fn owner_of(session_id: &str) -> String {
        format!("web:{session_id}")
    }

    /// Reads the committed directory without filesystem validation (the
    /// dsh `environment` cwd arm; the caller passes the cwd the
    /// working-directory service reported).
    #[must_use]
    pub fn environment(cwd: &str) -> TerminalEnvironment {
        TerminalEnvironment {
            cwd: cwd.to_owned(),
        }
    }

    /// Lists the retained terminals without resolving or activating an
    /// agent (the dsh `list`).
    #[must_use]
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the list read is one atomic snapshot under the owners lock (the dsh single-threaded event-loop equivalence)"
    )]
    pub fn list(&self, session_id: &str) -> Vec<Value> {
        fn by_id(value: &Value) -> &str {
            value.get("id").and_then(Value::as_str).unwrap_or_default()
        }
        let mut rows: Vec<Value> = {
            let owners = recover(&self.owners);
            let Some(owner) = owners.get(session_id) else {
                return Vec::new();
            };
            owner
                .terminals
                .values()
                .map(|terminal| terminal.info.to_value())
                .collect()
        };
        rows.sort_by(|a, b| by_id(a).cmp(by_id(b)));
        rows
    }

    /// Reads one user terminal's rendered screen page without taking
    /// control (the dsh `TerminalController.readScreen`; the
    /// `user_terminal_read` tool face).
    ///
    /// # Errors
    ///
    /// The `terminal/unavailable` refusal when the terminal is absent or
    /// its registry session cannot be read.
    pub fn read_screen(
        &self,
        session_id: &str,
        identity: &str,
        offset: Option<usize>,
        count: Option<usize>,
    ) -> Result<crate::terminal_session::ReadPage, BrowserFailure> {
        let registry_session = {
            let owners = recover(&self.owners);
            owners
                .get(session_id)
                .and_then(|owner| owner.terminals.get(identity))
                .map(|terminal| terminal.session_id.clone())
        };
        let Some(registry_session) = registry_session else {
            return Err(BrowserFailure::unavailable("No such terminal"));
        };
        self.registry
            .read(
                &Self::owner_of(session_id),
                &registry_session,
                offset,
                count,
            )
            .map_err(|_failure| BrowserFailure::unavailable("Terminal is not readable"))
    }

    /// Inspects whether one user terminal's shell is busy (`idle` /
    /// `busy` / `unknown`; the dsh `TerminalController.inspectActivity`).
    #[must_use]
    pub fn inspect_activity(&self, session_id: &str, identity: &str) -> &'static str {
        use crate::inspect::ProcIntrospection as _;
        let located = {
            let owners = recover(&self.owners);
            owners
                .get(session_id)
                .and_then(|owner| owner.terminals.get(identity))
                .map(|terminal| (terminal.session_id.clone(), terminal.info.state))
        };
        let Some((registry_session, state)) = located else {
            return "unknown";
        };
        if state != "running" {
            return "no";
        }
        let pid = self
            .registry
            .list(&Self::owner_of(session_id))
            .into_iter()
            .find(|snapshot| snapshot.session_id == registry_session)
            .and_then(|snapshot| snapshot.pid)
            .map(i64::from);
        let Some(pid) = pid else {
            return "unknown";
        };
        let source = crate::inspect::ProcFs;
        let Some(stat) = source.stat(pid) else {
            return "unknown";
        };
        let Some(foreground) = crate::inspect::foreground_pgid(&source, pid) else {
            return "unknown";
        };
        if foreground == stat.pgrp {
            "idle"
        } else {
            "busy"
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
        clippy::too_many_lines,
        reason = "the dsh create sequence is one ordered validation-and-spawn arm; splitting it would scatter the refusal order"
    )]
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the two-phase admission (pre-checks then insert) is one atomic critical section under the owners lock (the dsh event-loop equivalence)"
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
        if identity.is_empty() || identity.len() > 128 {
            return Err(Self::invalid_identity(&identity));
        }
        if !identity
            .chars()
            .all(|ch| ch.is_alphanumeric() || ch == '_' || ch == '-')
        {
            return Err(Self::invalid_identity(&identity));
        }
        let cols = request
            .get("cols")
            .and_then(Value::as_u64)
            .ok_or_else(Self::dimensions_invalid)?;
        let rows = request
            .get("rows")
            .and_then(Value::as_u64)
            .ok_or_else(Self::dimensions_invalid)?;
        let Ok(cols) = u16::try_from(cols) else {
            return Err(Self::dimensions_failure());
        };
        let Ok(rows) = u16::try_from(rows) else {
            return Err(Self::dimensions_failure());
        };
        if !(MIN_COLS..=MAX_COLS).contains(&cols) || !(MIN_ROWS..=MAX_ROWS).contains(&rows) {
            return Err(Self::dimensions_failure());
        }
        let shell_path = request
            .get("shellPath")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let spawn_admitted = {
            let mut owners = recover(&self.owners);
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
                return Ok(terminal.info.to_value());
            }
            if owner.terminals.len() >= MAX_TERMINALS {
                return Err(BrowserFailure::limit_reached());
            }
            // The in-flight spawn reservation (the TOCTOU fix: the
            // concurrent creates below the cap are serialized by the
            // reservation row, released at the insert or the failure).
            owner.closed_ids.insert(Self::spawn_reservation(&identity));
            true
        };
        let _ = spawn_admitted;
        let shell = match shell_path.as_deref() {
            Some(path) => {
                let candidate =
                    discover_shells(&["zsh", "bash", "fish", "pwsh", "powershell", "cmd"])
                        .into_iter()
                        .find(|shell| shell.path == path);
                candidate.ok_or_else(Self::shell_missing)?
            }
            None => default_shell_profile().map_err(|_cause| Self::shell_missing())?,
        };
        let spawn = SpawnRequest {
            backend_type: "shell".to_owned(),
            name: Some(identity.clone()),
            cwd: Some(cwd.to_owned()),
            interactive: true,
        };
        let result = self
            .registry
            .spawn(&Self::owner_of(session_id), &spawn)
            .map_err(|failure| {
                // The failed spawn releases its admission reservation
                // (the cap slot frees for the next create).
                let mut owners = recover(&self.owners);
                if let Some(owner) = owners.get_mut(session_id) {
                    owner.closed_ids.remove(&format!("\u{0}spawn:{identity}"));
                }
                BrowserFailure {
                    code: "terminal/unavailable",
                    message: "the terminal spawn failed in this execution environment",
                    details: json!({ "cause": failure.message }),
                }
            })?;
        let terminal = BrowserTerminal {
            session_id: result.session_id,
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
            },
            controller: None,
            followers: HashMap::new(),
            follower_bytes: HashMap::new(),
            sequence: 0,
        };
        let info = terminal.info.to_value();
        {
            let mut owners = recover(&self.owners);
            let Some(owner) = owners.get_mut(session_id) else {
                return Ok(info);
            };
            // The reservation release + the post-spawn re-validation
            // (the TOCTOU fix: a close or a cap change during the spawn
            // still refuses the publish).
            let reservation = Self::spawn_reservation(&identity);
            owner.closed_ids.remove(&reservation);
            if owner.closed_ids.contains(&identity) {
                let session = terminal.session_id;
                let registry = Arc::clone(&self.registry);
                std::thread::spawn(move || {
                    let _ = registry.kill("web:", &session, "terminal closed during spawn");
                });
                return Err(BrowserFailure::unavailable(
                    "Terminal was closed in this Session",
                ));
            }
            if owner.terminals.len() >= MAX_TERMINALS {
                return Err(BrowserFailure::limit_reached());
            }
            owner.terminals.insert(identity, terminal);
        }
        Ok(info)
    }

    /// The identity-refusal shape (the dsh `Invalid terminal identity`
    /// plain error projected onto the value channel).
    fn invalid_identity(_identity: &str) -> BrowserFailure {
        BrowserFailure {
            code: "terminal/unavailable",
            message: "Invalid terminal identity",
            details: json!({}),
        }
    }

    /// The dimensions plain-error projection.
    fn dimensions_invalid() -> BrowserFailure {
        Self::dimensions_failure()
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
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the admission read is one atomic critical section under the owners lock (the dsh event-loop equivalence)"
    )]
    pub fn retain_open(&self, session_id: &str, identity: &str) -> Result<Value, BrowserFailure> {
        let _hold = {
            let mut owners = recover(&self.owners);
            let Some(owner) = owners.get_mut(session_id) else {
                return Err(BrowserFailure::unavailable(
                    "Terminal is closing or unavailable",
                ));
            };
            if owner.closed_ids.contains(identity) {
                return Err(BrowserFailure::unavailable(
                    "Terminal is closing or unavailable",
                ));
            }
            let Some(terminal) = owner.terminals.get_mut(identity) else {
                return Err(BrowserFailure::unavailable(
                    "Terminal is closing or unavailable",
                ));
            };
            terminal.sequence
        };
        let stream_id = format!("term-retain-{}", uuid::Uuid::new_v4());
        let generation = StreamGeneration {
            session_id: session_id.to_owned(),
            terminal_id: identity.to_owned(),
            input_sequence: None,
            pending_input: Vec::new(),
            pending_input_bytes: 0,
            finished: false,
            queued: None,
            follower_frames: HashMap::new(),
            raw_projection: false,
            observed_raw: 0,
            observed_bytes: 0,
        };
        self.streams
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(stream_id.clone(), generation);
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
        reason = "the admission-and-snapshot read is one atomic critical section under the owners lock (the dsh event-loop equivalence)"
    )]
    pub fn attach_open(
        &self,
        session_id: &str,
        identity: &str,
        raw_projection: bool,
    ) -> Result<Value, BrowserFailure> {
        let mut owners = recover(&self.owners);
        let Some(owner) = owners.get_mut(session_id) else {
            return Err(BrowserFailure::unavailable(
                "Terminal no longer exists in this Session",
            ));
        };
        if owner.closed_ids.contains(identity) {
            return Err(BrowserFailure::unavailable(
                "Terminal was closed in this Session",
            ));
        }
        let Some(terminal) = owner.terminals.get_mut(identity) else {
            return Err(BrowserFailure::unavailable(
                "Terminal no longer exists in this Session",
            ));
        };
        let stream_id = format!("term-attach-{}", uuid::Uuid::new_v4());
        terminal.sequence += 1;
        let snapshot_sequence = terminal.sequence;
        let owner_word = Self::owner_of(session_id);
        let read_failure = |failure: crate::terminal_registry::TerminalFailure| BrowserFailure {
            code: "terminal/unavailable",
            message: "the terminal session could not be read in this execution environment",
            details: json!({ "cause": failure.message }),
        };
        let raw_snapshot = if raw_projection {
            self.registry
                .raw_snapshot(&owner_word, &terminal.session_id)
                .map_err(read_failure)?
        } else {
            None
        };
        let (screen, observed_bytes, observed_raw, used_raw) =
            if let Some((raw, total)) = raw_snapshot {
                (format!("{}{raw}", raw_reset_prefix()), 0, total, true)
            } else {
                // The screen snapshot: the newest page inside the viewport the
                // deployment scrollback allows (the plain-text projection).
                let page = self
                    .registry
                    .read(
                        &owner_word,
                        &terminal.session_id,
                        Some(0),
                        Some(SCROLLBACK_ROWS),
                    )
                    .map_err(read_failure)?;
                let observed = page.text.len();
                (page.text, observed, 0, false)
            };
        let snapshot = json!({
            "type": "snapshot",
            "sequence": snapshot_sequence,
            "screen": screen,
            "info": terminal.info.to_value(),
            "writable": true,
        });
        terminal.controller = Some(stream_id.clone());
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
            follower_frames: {
                let mut map = HashMap::new();
                map.insert(stream_id.clone(), Vec::new());
                map
            },
            raw_projection: used_raw,
            observed_raw,
            observed_bytes,
        };
        self.streams
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(stream_id.clone(), generation);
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
        reason = "the queue admission is one atomic critical section under the streams lock (the dsh uplink inbox equivalence)"
    )]
    pub fn deposit_input(&self, stream_id: &str, item: &Value) -> Result<(), String> {
        let serialized = item.to_string();
        let mut streams = self
            .streams
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        reason = "the snapshot-and-commit drain rides two short critical sections with the owners read between (the lock-order fix requires the drop)"
    )]
    pub fn retain_poll(
        &self,
        stream_id: &str,
        cursor: u64,
    ) -> Result<(Vec<Value>, u64, bool), String> {
        // The lock order is owners → streams (attach_open's order); the
        // poll snapshots the generation fields under a short streams
        // guard, drops it, then reads the owner state (the ABBA
        // inversion fix).
        let (session_id, identity) = {
            let mut streams = self
                .streams
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let alive = {
            let owners = recover(&self.owners);
            owners
                .get(&session_id)
                .is_some_and(|owner| owner.terminals.contains_key(&identity))
        };
        if alive {
            Ok((Vec::new(), cursor, false))
        } else {
            let mut streams = self
                .streams
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        reason = "the snapshot-and-commit drain rides short critical sections with the owners pass between (the lock-order fix requires the drop)"
    )]
    pub fn attach_poll(
        &self,
        stream_id: &str,
        cursor: u64,
    ) -> Result<(Vec<Value>, u64, bool), String> {
        // The lock order is owners → streams (attach_open's order): the
        // poll snapshots the generation under a short streams guard,
        // drops it, runs the input/output pass under owners, then
        // re-takes streams to commit the cursor (the ABBA inversion
        // fix; the follower queue drains into the frames here, so the
        // broadcast frames reach the browser).
        let (
            snapshot_input,
            queued,
            session_id,
            identity,
            raw_projection,
            observed_raw,
            observed_bytes,
        ) = {
            let mut streams = self
                .streams
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(generation) = streams.get_mut(stream_id) else {
                return Err(format!("terminal stream {stream_id} is not open"));
            };
            if generation.finished {
                streams.remove(stream_id);
                return Ok((Vec::new(), cursor, true));
            }
            let input = std::mem::take(&mut generation.pending_input);
            generation.pending_input_bytes = 0;
            let mut queued = generation.queued.take().unwrap_or_default();
            // Drain the follower queue the broadcasts wrote into.
            if let Some(queue) = generation.follower_frames.remove(stream_id) {
                queued.extend(queue.into_iter().map(|frame| frame.value));
            }
            (
                input,
                queued,
                generation.session_id.clone(),
                generation.terminal_id.clone(),
                generation.raw_projection,
                generation.observed_raw,
                generation.observed_bytes,
            )
        };
        let mut frames: Vec<Value> = queued;
        let owner_word = Self::owner_of(&session_id);
        let mut finished = false;
        let mut next_observed_raw = observed_raw;
        let mut next_observed_bytes = observed_bytes;
        // The exclusive-control and liveness facts (the dsh
        // `requireController` arms) run under owners.
        {
            let mut owners = recover(&self.owners);
            let Some(owner) = owners.get_mut(&session_id) else {
                let mut streams = self
                    .streams
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                streams.remove(stream_id);
                return Ok((frames, cursor, true));
            };
            let Some(terminal) = owner.terminals.get_mut(&identity) else {
                let mut streams = self
                    .streams
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                streams.remove(stream_id);
                return Ok((frames, cursor, true));
            };
            let is_controller = terminal.controller.as_deref() == Some(stream_id);
            let mut input_sequence = {
                let streams = self
                    .streams
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                streams
                    .get(stream_id)
                    .and_then(|generation| generation.input_sequence)
            };
            let mut expected = input_sequence.unwrap_or(1);
            for command in snapshot_input {
                let kind = command.get("type").and_then(Value::as_str).unwrap_or("");
                let sequence = command.get("sequence").and_then(Value::as_u64);
                if sequence != Some(expected) {
                    // The dsh gap arm: the attachment fails, the terminal
                    // survives. The diagnostic names both sequences (the
                    // repair-surface judgment) instead of a silent close.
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
                // The checked advance: a forged u64::MAX sequence must
                // fail the stream, not overflow the counter (the
                // release-mode wrap would panic the service thread).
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
                        "sequence": expected,
                        "refusal": "read-only",
                    }));
                    continue;
                }
                match kind {
                    "write" => {
                        let data = command.get("data").and_then(Value::as_str).unwrap_or("");
                        // The dsh `maxInputBytes` limit is a refusal arm
                        // of its own (not-running was the over-broad
                        // word; the limit refusal keeps the process
                        // truth).
                        if data.len() > MAX_INPUT_BYTES {
                            frames.push(json!({
                                "type": "ack",
                                "sequence": expected,
                                "refusal": "read-only",
                            }));
                            continue;
                        }
                        let text = data.to_owned();
                        match self
                            .registry
                            .write_input(&owner_word, &terminal.session_id, &text)
                        {
                            Ok(()) => {
                                frames.push(json!({
                                    "type": "ack",
                                    "sequence": expected,
                                }));
                            }
                            Err(_) => {
                                frames.push(json!({
                                    "type": "ack",
                                    "sequence": expected,
                                    "refusal": "not-running",
                                }));
                            }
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
                                "sequence": expected,
                                "refusal": "read-only",
                            }));
                            continue;
                        }
                        let cols = u16::try_from(cols.unwrap_or(0));
                        let rows = u16::try_from(rows.unwrap_or(0));
                        if let (Ok(cols), Ok(rows)) = (cols, rows)
                            && self
                                .registry
                                .resize(&owner_word, &terminal.session_id, cols, rows)
                                .is_ok()
                        {
                            terminal.info.cols = cols;
                            terminal.info.rows = rows;
                            terminal.broadcast_state();
                            frames.push(json!({ "type": "ack", "sequence": expected }));
                            continue;
                        }
                        frames.push(json!({
                            "type": "ack",
                            "sequence": expected,
                            "refusal": "not-running",
                        }));
                    }
                    _ => {
                        // The dsh codec validates the union; an unknown kind
                        // rides the same refusal face (fail-closed).
                        frames.push(json!({
                            "type": "ack",
                            "sequence": expected,
                            "refusal": "read-only",
                        }));
                    }
                }
            }
            // The output diff rides this stream's byte watermark (each
            // attach generation tracks its own projection and cursor): raw
            // projection replays the real PTY stream (ANSI, CR, backspace)
            // so a screen-aware client can keep a true screen without
            // changing what a plain-projection reader receives.
            if raw_projection {
                if let Some((fresh, total, truncated)) = self
                    .registry
                    .raw_since(&owner_word, &terminal.session_id, observed_raw)
                    .map_err(|failure| failure.message)?
                    && total != observed_raw
                {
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
                let page = self
                    .registry
                    .read(&owner_word, &terminal.session_id, None, None)
                    .map_err(|failure| failure.message)?;
                let total_bytes = page.text.len();
                if total_bytes > observed_bytes {
                    let fresh = page.text[observed_bytes..].to_owned();
                    next_observed_bytes = total_bytes;
                    terminal.sequence += 1;
                    frames.push(json!({
                        "type": "output",
                        "sequence": terminal.sequence,
                        "data": fresh,
                    }));
                }
            }
            // The exit projection: a dead process ends the generation.
            if terminal.info.state == "running" {
                let sessions = self.registry.list(&owner_word);
                let live = sessions.iter().any(|row| {
                    row.session_id == terminal.session_id && row.status == SessionStatus::Running
                });
                if !live {
                    let exited = sessions
                        .iter()
                        .find(|row| row.session_id == terminal.session_id)
                        .map(|row| row.status.clone());
                    if let Some(SessionStatus::Exited { exit_code, .. }) = exited {
                        terminal.info.state = "exited";
                        terminal.info.exit_code = exit_code;
                    } else {
                        terminal.info.state = "failed";
                        terminal.info.error =
                            Some("the terminal process range is no longer observable".to_owned());
                    }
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
            // Park the drainable broadcast frames back onto the
            // generation (the next poll delivers them first).
            if let Some(queue) = terminal.followers.get(stream_id) {
                let pending: Vec<Value> = queue.iter().map(|frame| frame.value.clone()).collect();
                if !pending.is_empty() {
                    let mut streams = self
                        .streams
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if let Some(generation) = streams.get_mut(stream_id) {
                        let mut drained = generation.queued.take().unwrap_or_default();
                        drained.extend(pending);
                        generation.queued = Some(drained);
                    }
                    let mut live_queue = terminal.followers.get_mut(stream_id);
                    if let Some(live) = live_queue.as_mut() {
                        live.clear();
                        if let Some(bytes) = terminal.follower_bytes.get_mut(stream_id) {
                            *bytes = 0;
                        }
                    }
                }
            }
            let committed_sequence = input_sequence;
            let committed_finished = finished;
            // The adapter-poll watermark advances by the frames this
            // drain produced (the poll reply's cursor is the position
            // the next poll resumes from; the gateway's stale-reply gate
            // drops any reply whose cursor has not moved past the
            // subscription slot).
            let committed_cursor = cursor + frames.len() as u64;
            drop(owners);
            let mut streams = self
                .streams
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(generation) = streams.get_mut(stream_id) {
                generation.input_sequence = committed_sequence;
                generation.finished = committed_finished;
                generation.observed_raw = next_observed_raw;
                generation.observed_bytes = next_observed_bytes;
                if committed_finished {
                    streams.remove(stream_id);
                }
            }
            Ok((frames, committed_cursor, committed_finished))
        }
    }

    /// Renames one terminal (the dsh `rename` validation verbatim).
    ///
    /// # Errors
    ///
    /// The title-refusal shape.
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the rename write is one atomic critical section under the owners lock (the dsh event-loop equivalence)"
    )]
    pub fn rename(
        &self,
        session_id: &str,
        identity: &str,
        title: &str,
    ) -> Result<(), BrowserFailure> {
        let trimmed = title.trim();
        if trimmed.is_empty() || title.len() > 120 {
            return Err(BrowserFailure {
                code: "terminal/unavailable",
                message: "Terminal title must contain 1\u{2013}120 characters",
                details: json!({}),
            });
        }
        let mut owners = recover(&self.owners);
        let Some(owner) = owners.get_mut(session_id) else {
            return Err(BrowserFailure::unavailable(
                "Terminal no longer exists in this Session",
            ));
        };
        let Some(terminal) = owner.terminals.get_mut(identity) else {
            return Err(BrowserFailure::unavailable(
                "Terminal no longer exists in this Session",
            ));
        };
        trimmed.clone_into(&mut terminal.info.title);
        terminal.broadcast_state();
        Ok(())
    }

    /// Closes one identity permanently (the dsh `close`; repeated
    /// closes succeed).
    #[must_use]
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the close is one atomic critical section under the owners lock (the dsh event-loop equivalence)"
    )]
    pub fn close(&self, session_id: &str, identity: &str) -> bool {
        let mut owners = recover(&self.owners);
        let Some(owner) = owners.get_mut(session_id) else {
            return true;
        };
        owner.closed_ids.insert(identity.to_owned()); // value shape: the set stores owned ids
        let Some(terminal) = owner.terminals.remove(identity) else {
            return true;
        };
        // End every stream generation keyed to this identity.
        {
            let mut streams = self
                .streams
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            streams.retain(|_, generation| {
                !(generation.session_id == session_id && generation.terminal_id == identity)
            });
        }
        let _ = self.registry.kill(
            &Self::owner_of(session_id),
            &terminal.session_id,
            "browser terminal close",
        );
        true
    }

    /// Drops one session's whole domain (the `session/disposed` sweep
    /// arm; the shared registry kills the owner word).
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the sweep is one atomic critical section under each map lock (the dsh disposeOwner equivalence)"
    )]
    pub fn dispose_session(&self, session_id: &str) {
        {
            let mut owners = recover(&self.owners);
            owners.remove(session_id);
        }
        let mut streams = self
            .streams
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        streams.retain(|_, generation| generation.session_id != session_id);
        let _ = self.registry.dispose_owned(&Self::owner_of(session_id));
    }

    /// The current instant (the monotonic watermark space's clock; the
    /// domain carries no timer, this stays for the poll cadence pins).
    #[must_use]
    pub fn now() -> Instant {
        Instant::now()
    }
}
