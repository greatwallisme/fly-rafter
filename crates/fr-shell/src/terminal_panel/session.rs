// Rust guideline compliant 2026-12-31
//! One sidebar terminal behind the terminal registry: sends, screen
//! reads, signals and release to the person (the dsh
//! `terminal-panel/src/session.ts`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fr_sandbox::seam::SandboxExecutionPolicy;

use crate::recover;
use crate::terminal::TerminalForeground;
use crate::terminal_browser::{AgentTerminalError, AgentTerminalErrorCode, AgentTerminalHandle};
use crate::terminal_registry::BackendSession;
use crate::terminal_session::{CloseSlot, ReadPage, SendOperation, SessionStatus, WaitReason};

/// Refusal the model receives while the person controls an Agent
/// terminal.
pub const TAKEN_OVER: &str = "The user has taken over this terminal; read it with terminal_read or open a new terminal. You can send to it again after the user hands it back, when terminal_list shows control=agent.";

/// Refusal the model receives once the Session's sandbox policy differs
/// from the one the terminal launched under.
pub const POLICY_CHANGED: &str = "The session sandbox settings changed after this terminal opened, so it no longer accepts input; open a new terminal with terminal_open. You can still read, signal or close this one.";

/// Lines returned by `terminal_read` when the model names no count.
const DEFAULT_READ_LINES: usize = 500;

/// The Agent terminal capabilities a session uses.
pub(crate) type PanelTerminal = AgentTerminalHandle;

/// Thresholds that decide when a send returns, and the byte bound of
/// returned text.
#[derive(Debug, Clone)]
pub(crate) struct PanelSendOptions {
    /// Silence after which a send checks whether the shell waits for input.
    pub prompt_silence_ms: u64,
    /// Minimum interval between foreground process inspections.
    pub probe_interval_ms: u64,
    /// Output silence that ends a send as `inferred_idle`.
    pub idle_silence_ms: u64,
    /// Bound on one send.
    pub timeout_ms: u64,
    /// Maximum UTF-8 bytes in returned text.
    pub max_read_bytes: usize,
}

/// The sandbox policy an Agent terminal launched under and the policy its
/// Session resolves now.
pub(crate) struct PanelTerminalPolicy {
    /// The launch policy.
    pub launched: SandboxExecutionPolicy,
    /// Resolves the Session's current policy.
    pub current: Arc<dyn Fn() -> Result<SandboxExecutionPolicy, String> + Send + Sync>,
}

/// Whether two resolved policies confine commands the same way (the dsh
/// `samePolicy`: mode, workspace root and extra writable roots).
#[must_use]
pub(crate) fn same_policy(left: &SandboxExecutionPolicy, right: &SandboxExecutionPolicy) -> bool {
    let roots = |policy: &SandboxExecutionPolicy| {
        let mut roots = policy.additional_writable_roots.clone().unwrap_or_default();
        roots.sort();
        roots.join("\0")
    };
    left.mode == right.mode
        && left.workspace_root == right.workspace_root
        && roots(left) == roots(right)
}

/// The newest complete UTF-8 suffix of `text` within `max_bytes`.
#[must_use]
pub(crate) fn newest_bytes(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut start = text.len() - max_bytes;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_owned()
}

/// Translates the controller's takeover refusal into the model-facing
/// explanation.
fn model_error(error: &AgentTerminalError) -> String {
    if error.code == AgentTerminalErrorCode::UserControl {
        TAKEN_OVER.to_owned()
    } else {
        error.message.clone()
    }
}

/// Whether the shell is back at its prompt or the foreground program
/// waits for terminal input (the dsh `waitsForInput`).
#[must_use]
fn waits_for_input(terminal: &PanelTerminal, foreground: Option<&TerminalForeground>) -> bool {
    foreground.is_some_and(|facts| {
        facts.process_group_id == i64::from(terminal.pid()) || facts.input_waiting
    })
}

/// Wait until the shell has printed, gone silent and owns the foreground,
/// then render the startup screen (the dsh `startup`).
///
/// # Errors
///
/// The dsh startup exit and timeout texts.
pub(crate) fn startup(
    terminal: &PanelTerminal,
    startup_silence_ms: u64,
    startup_timeout_ms: u64,
    probe_interval_ms: u64,
    max_read_bytes: usize,
) -> Result<String, String> {
    let started_at = Instant::now();
    let deadline = started_at + Duration::from_millis(startup_timeout_ms);
    let mut revision = terminal.revision();
    let printed = !terminal.scrollback_text().is_empty();
    let mut last_change = printed.then_some(started_at);
    let mut last_probe: Option<Instant> = None;
    loop {
        if terminal.info().state != "running" {
            return Err("The terminal shell exited during startup".to_owned());
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(format!(
                "The terminal shell did not reach its prompt within {startup_timeout_ms} ms"
            ));
        }
        let silence_due = last_change
            .is_some_and(|at| now.duration_since(at) >= Duration::from_millis(startup_silence_ms));
        let probe_due = last_probe
            .is_none_or(|at| now.duration_since(at) >= Duration::from_millis(probe_interval_ms));
        if silence_due && probe_due {
            last_probe = Some(now);
            let foreground = terminal.inspect_foreground();
            if terminal.revision() != revision {
                revision = terminal.revision();
                last_change = Some(Instant::now());
                continue;
            }
            if foreground.is_none() || waits_for_input(terminal, foreground.as_ref()) {
                break;
            }
            continue;
        }
        let wake = last_change.map_or(deadline, |at| {
            let silence_at = at + Duration::from_millis(startup_silence_ms);
            let probe_at = last_probe.map_or(silence_at, |probe| {
                probe + Duration::from_millis(probe_interval_ms)
            });
            deadline.min(silence_at.max(probe_at))
        });
        let wait = wake
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(1));
        let changed = terminal.changed_within(revision, wait);
        if changed || terminal.revision() != revision {
            revision = terminal.revision();
            last_change = Some(Instant::now());
        }
    }
    let text = terminal.scrollback_text();
    Ok(newest_bytes(&text, max_read_bytes))
}

/// Reads the next screen-text delta since `seen` and appends it to the
/// send operation.
fn sync_output(terminal: &PanelTerminal, seen: &mut String, op: &SendOperation) {
    let current = terminal.scrollback_text();
    if current == *seen {
        return;
    }
    if let Some(fresh) = current.strip_prefix(seen.as_str()) {
        op.append(fresh);
    } else {
        op.append(&current);
    }
    *seen = current;
}

/// The settled session status from the terminal metadata (the dsh
/// `statusOf`).
fn status_of(terminal: &PanelTerminal) -> SessionStatus {
    let info = terminal.info();
    if info.state == "running" {
        SessionStatus::Running
    } else {
        SessionStatus::Exited {
            exit_code: info.exit_code,
            signal: None,
        }
    }
}

/// Starts one send: writes the input, then waits for readiness, silence,
/// the deadline or the end of the session.
fn run_send(
    terminal: &PanelTerminal,
    op: &Arc<SendOperation>,
    text: &str,
    submit: bool,
    options: &PanelSendOptions,
    closing: &AtomicBool,
) {
    let mut seen = terminal.scrollback_text();
    let input = format!("{text}{}", if submit { "\r" } else { "" });
    if !input.is_empty()
        && let Err(error) = terminal.write(&input)
    {
        op.fail(&model_error(&error));
        return;
    }
    let started_at = Instant::now();
    let mut revision = terminal.revision();
    let mut last_change = started_at;
    let mut last_probe: Option<Instant> = None;
    let mut write_issued = !input.is_empty();
    let mut interrupted = false;
    loop {
        if closing.load(Ordering::Acquire) {
            sync_output(terminal, &mut seen, op);
            op.settle(
                WaitReason::SessionExit,
                status_of(terminal),
                terminal.scrollback_truncated(),
            );
            return;
        }
        let info = terminal.info();
        if info.state != "running" {
            sync_output(terminal, &mut seen, op);
            op.settle(
                WaitReason::SessionExit,
                status_of(terminal),
                terminal.scrollback_truncated(),
            );
            return;
        }
        let now = Instant::now();
        if now.duration_since(started_at) >= Duration::from_millis(options.timeout_ms) {
            sync_output(terminal, &mut seen, op);
            op.settle(
                WaitReason::Timeout,
                status_of(terminal),
                terminal.scrollback_truncated(),
            );
            return;
        }
        if now.duration_since(last_change) >= Duration::from_millis(options.idle_silence_ms) {
            sync_output(terminal, &mut seen, op);
            op.settle(
                WaitReason::InferredIdle,
                status_of(terminal),
                terminal.scrollback_truncated(),
            );
            return;
        }
        if op.cancel_requested() && write_issued && !interrupted {
            write_issued = false;
            interrupted = true;
            let _ignored = terminal.signal("SIGINT");
        }
        let probe_due = last_probe.is_none_or(|at| {
            now.duration_since(at) >= Duration::from_millis(options.probe_interval_ms)
        });
        if now.duration_since(last_change) >= Duration::from_millis(options.prompt_silence_ms)
            && probe_due
        {
            last_probe = Some(now);
            let foreground = terminal.inspect_foreground();
            if terminal.revision() != revision {
                revision = terminal.revision();
                last_change = Instant::now();
                sync_output(terminal, &mut seen, op);
            } else if waits_for_input(terminal, foreground.as_ref()) {
                sync_output(terminal, &mut seen, op);
                op.settle(
                    WaitReason::StdinRead,
                    status_of(terminal),
                    terminal.scrollback_truncated(),
                );
                return;
            }
            continue;
        }
        let deadline = started_at + Duration::from_millis(options.timeout_ms);
        let idle_at = last_change + Duration::from_millis(options.idle_silence_ms);
        let prompt_at = last_change + Duration::from_millis(options.prompt_silence_ms);
        let probe_at = last_probe.map_or(prompt_at, |at| {
            at + Duration::from_millis(options.probe_interval_ms)
        });
        let wake = deadline.min(idle_at).min(prompt_at.max(probe_at));
        let wait = wake
            .saturating_duration_since(Instant::now())
            .clamp(Duration::from_millis(1), Duration::from_millis(20));
        let changed = terminal.changed_within(revision, wait);
        if changed || terminal.revision() != revision {
            revision = terminal.revision();
            last_change = Instant::now();
        }
        sync_output(terminal, &mut seen, op);
    }
}

/// Registry session over one Agent terminal; closing ends a terminal the
/// Agent controls and only gives up one the person took over. Sends are
/// refused while the person controls it and accepted again after a
/// hand-back. The shell keeps its launch policy, so a send is refused
/// once the Session resolves a different one.
pub(crate) struct PanelTerminalSession {
    terminal: PanelTerminal,
    motd: String,
    options: PanelSendOptions,
    policy: PanelTerminalPolicy,
    active: Arc<Mutex<Option<Arc<SendOperation>>>>,
    closing: Arc<AtomicBool>,
}

impl std::fmt::Debug for PanelTerminalSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PanelTerminalSession")
            .finish_non_exhaustive()
    }
}

impl PanelTerminalSession {
    /// Assembles one Registry session over a committed Agent terminal.
    #[must_use]
    pub(crate) fn new(
        terminal: PanelTerminal,
        motd: String,
        options: PanelSendOptions,
        policy: PanelTerminalPolicy,
    ) -> Self {
        Self {
            terminal,
            motd,
            options,
            policy,
            active: Arc::new(Mutex::new(None)),
            closing: Arc::new(AtomicBool::new(false)),
        }
    }

    /// The dsh `startSend` validation and operation launch.
    fn start_panel_send(
        self: &Arc<Self>,
        text: &str,
        submit: bool,
    ) -> Result<Arc<SendOperation>, String> {
        if self.closing.load(Ordering::Acquire) {
            return Err("PTY session is closing".to_owned());
        }
        {
            let active = recover(&self.active);
            if active.is_some() {
                return Err("PTY session already has an active send".to_owned());
            }
        }
        let info = self.terminal.info();
        if info.state != "running" {
            return Err("PTY session has exited".to_owned());
        }
        if info.control != "agent" {
            return Err(TAKEN_OVER.to_owned());
        }
        let current = (self.policy.current)()?;
        if !same_policy(&self.policy.launched, &current) {
            return Err(POLICY_CHANGED.to_owned());
        }
        let op = SendOperation::new(self.options.max_read_bytes, Instant::now());
        {
            let mut active = recover(&self.active);
            if active.is_some() {
                return Err("PTY session already has an active send".to_owned());
            }
            *active = Some(Arc::clone(&op));
        }
        let terminal = self.terminal.clone();
        let options = self.options.clone();
        let closing = Arc::clone(&self.closing);
        let active = Arc::clone(&self.active);
        let text = text.to_owned();
        let send_op = Arc::clone(&op);
        let spawn = std::thread::Builder::new()
            .name("fr-shell-panel-send".to_owned())
            .spawn(move || {
                run_send(&terminal, &send_op, &text, submit, &options, &closing);
                let mut slot = recover(&active);
                if slot
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &send_op))
                {
                    *slot = None;
                }
            });
        if let Err(error) = spawn {
            let mut active = recover(&self.active);
            *active = None;
            drop(active);
            let message = format!("panel send thread spawn failed: {error}");
            op.fail(&message);
            return Err(message);
        }
        Ok(op)
    }
}

impl crate::host_exit::HostExitTarget for PanelTerminalSession {
    fn terminate_for_host_exit(&self) {
        self.terminal.terminate_for_host_exit();
    }
}

impl BackendSession for PanelTerminalSession {
    fn pid(&self) -> Option<u32> {
        Some(self.terminal.pid())
    }

    fn control(&self) -> Option<String> {
        Some(self.terminal.info().control.to_owned())
    }

    fn status(&self) -> SessionStatus {
        status_of(&self.terminal)
    }

    fn motd(&self) -> String {
        self.motd.clone()
    }

    fn read(&self, offset: Option<usize>, count: Option<usize>) -> Result<ReadPage, String> {
        let offset = offset.unwrap_or(0);
        let count = count.unwrap_or(DEFAULT_READ_LINES);
        if count == 0 {
            return Err("PTY read count must be a positive safe integer".to_owned());
        }
        self.terminal
            .read_page(Some(offset), Some(count))
            .map_err(|error| error.message)
    }

    fn signal(&self, name: &str) -> Result<i64, String> {
        if self.closing.load(Ordering::Acquire) {
            return Err("PTY session is closing".to_owned());
        }
        self.terminal
            .signal(name)
            .map_err(|error| model_error(&error))
    }

    fn write_input(&self, _text: &str) -> Result<(), String> {
        Err("panel terminal input is controlled through the sidebar attach face".to_owned())
    }

    fn start_send(self: Arc<Self>, text: &str, submit: bool) -> Result<Arc<SendOperation>, String> {
        self.start_panel_send(text, submit)
    }

    fn resize(&self, _cols: u16, _rows: u16) -> Result<(), String> {
        Err("panel terminal resize is controlled through the sidebar attach face".to_owned())
    }

    fn close(self: Arc<Self>, _reason: &str) -> Arc<CloseSlot> {
        self.closing.store(true, Ordering::Release);
        let slot = Arc::new(CloseSlot::default());
        let terminal = self.terminal.clone();
        let fallback = self.terminal.clone();
        let close_slot = Arc::clone(&slot);
        let spawn = std::thread::Builder::new()
            .name("fr-shell-panel-close".to_owned())
            .spawn(move || {
                let result = terminal.close_or_release();
                {
                    let mut guard = recover(&close_slot.result);
                    *guard = Some(result);
                }
                close_slot.ready.notify_all();
            });
        if let Err(error) = spawn {
            settle_failed_close_spawn(&slot, &error, || fallback.close_or_release());
        }
        slot
    }
}

/// Settles a close whose thread failed to spawn: runs the close
/// synchronously so the Agent terminal is never left live and
/// unreachable, then publishes the combined outcome to the slot.
pub(super) fn settle_failed_close_spawn(
    slot: &CloseSlot,
    error: &std::io::Error,
    closer: impl FnOnce() -> Result<(), String>,
) {
    let result =
        closer().map_err(|cleanup| format!("panel close thread spawn failed: {error}; {cleanup}"));
    let mut guard = recover(&slot.result);
    *guard = Some(result);
    drop(guard);
    slot.ready.notify_all();
}
