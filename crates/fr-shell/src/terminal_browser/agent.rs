// Rust guideline compliant 2026-12-31
//! Agent sidebar terminals: the `AgentTerminal` handle over one
//! `BrowserTerminal` (dsh `api/terminal-controller/src/agent.ts`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::terminal::TerminalForeground;
use crate::terminal_session::{LocalPtySession, ReadPage};

use super::{
    BrowserFailure, BrowserTerminal, BrowserTerminals, MAX_AGENT_TERMINALS, MAX_TERMINALS,
    WebTerminalInfo,
};

/// Why an Agent operation on a terminal was refused (the dsh
/// `AgentTerminalErrorCode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentTerminalErrorCode {
    /// The person controls input.
    UserControl,
    /// The terminal process is not running.
    NotRunning,
    /// The terminal was closed or the backend failed.
    Unavailable,
}

/// A refused Agent terminal operation; the terminal and its other
/// attachments are unchanged.
#[derive(Debug, Clone)]
pub struct AgentTerminalError {
    /// Machine-routable refusal reason.
    pub code: AgentTerminalErrorCode,
    /// English description for logs and model-facing errors.
    pub message: String,
}

impl AgentTerminalError {
    /// One refusal.
    #[must_use]
    pub fn new(code: AgentTerminalErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// Launch parameters for an Agent terminal; the panel backend resolves
/// the directory, shell, confinement, and environment.
pub struct AgentTerminalLaunch {
    /// Caller-generated Host identity.
    pub id: String,
    /// Owning session identity.
    pub session_id: String,
    /// Tab title of 1–120 characters after whitespace trim.
    pub title: String,
    /// Absolute initial directory.
    pub cwd: String,
    /// Initial columns.
    pub cols: u16,
    /// Initial rows.
    pub rows: u16,
    /// Verified shell profile.
    pub shell: super::TerminalShell,
    /// Confined argv.
    pub argv: Vec<String>,
    /// Complete child environment.
    pub env: Vec<(String, String)>,
    /// Sandbox mode word the terminal launched under.
    pub sandbox_mode: &'static str,
    /// Screen/read byte bound (the panel `maxReadBytes`).
    pub max_read_bytes: usize,
    /// Confined history file removed after the shell ends.
    pub history_file: Option<String>,
}

impl std::fmt::Debug for AgentTerminalLaunch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentTerminalLaunch")
            .field("id", &self.id)
            .field("session_id", &self.session_id)
            .field("title", &self.title)
            .field("cwd", &self.cwd)
            .finish_non_exhaustive()
    }
}

/// The Agent's capability over one terminal it opened (the dsh
/// `AgentTerminal`).
#[derive(Clone)]
pub struct AgentTerminalHandle {
    browser: Arc<BrowserTerminals>,
    session_id: String,
    id: String,
    terminal: Arc<Mutex<BrowserTerminal>>,
    process: Arc<LocalPtySession>,
}

impl std::fmt::Debug for AgentTerminalHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentTerminalHandle")
            .field("id", &self.id)
            .field("session_id", &self.session_id)
            .finish_non_exhaustive()
    }
}

impl AgentTerminalHandle {
    /// Top-level process id of the terminal's shell.
    #[must_use]
    pub(crate) fn pid(&self) -> u32 {
        self.process.pid()
    }

    /// Current metadata, including control and process state.
    #[must_use]
    pub(crate) fn info(&self) -> WebTerminalInfo {
        let mut terminal = crate::recover(&self.terminal);
        terminal.refresh_state();
        terminal.info.clone()
    }

    /// Advances after applied output and published state changes.
    #[must_use]
    pub(crate) fn revision(&self) -> u64 {
        self.process.revision()
    }

    /// Whether the revision advanced past `after` within `timeout`.
    #[must_use]
    pub(crate) fn changed_within(&self, after: u64, timeout: Duration) -> bool {
        self.process.changed_within(after, timeout)
    }

    /// Writes Agent input in order with browser input and output.
    ///
    /// # Errors
    ///
    /// Refuses when the person controls the terminal or it is not running.
    pub(crate) fn write(&self, data: &str) -> Result<(), AgentTerminalError> {
        let terminal = crate::recover(&self.terminal);
        if terminal.closed || terminal.info.state != "running" {
            return Err(AgentTerminalError::new(
                AgentTerminalErrorCode::NotRunning,
                "The terminal is not running",
            ));
        }
        if terminal.info.control != "agent" {
            return Err(AgentTerminalError::new(
                AgentTerminalErrorCode::UserControl,
                "The user has taken over this terminal",
            ));
        }
        terminal
            .process
            .write_interactive_input(data)
            .map_err(|error| AgentTerminalError::new(AgentTerminalErrorCode::Unavailable, error))
    }

    /// Renders one newest-relative page of the retained screen.
    ///
    /// # Errors
    ///
    /// Refuses after the terminal was closed.
    pub(crate) fn read_page(
        &self,
        offset: Option<usize>,
        count: Option<usize>,
    ) -> Result<ReadPage, AgentTerminalError> {
        let terminal = crate::recover(&self.terminal);
        if terminal.closed {
            return Err(AgentTerminalError::new(
                AgentTerminalErrorCode::Unavailable,
                "The terminal was closed",
            ));
        }
        terminal
            .process
            .read(offset, count)
            .map_err(|error| AgentTerminalError::new(AgentTerminalErrorCode::Unavailable, error))
    }

    /// The retained plain scrollback text.
    #[must_use]
    pub(crate) fn scrollback_text(&self) -> String {
        self.process.scrollback_text()
    }

    /// Whether the retained scrollback evicted earlier output.
    #[must_use]
    pub(crate) fn scrollback_truncated(&self) -> bool {
        self.process.scrollback_truncated()
    }

    /// Synchronous host-exit force stop for the session's process tree.
    pub(crate) fn terminate_for_host_exit(&self) {
        let terminal = crate::recover(&self.terminal);
        crate::host_exit::HostExitTarget::terminate_for_host_exit(&*terminal.process);
    }

    /// Inspects the foreground process group (unknown failures become `None`).
    #[must_use]
    pub(crate) fn inspect_foreground(&self) -> Option<TerminalForeground> {
        self.process.inspect_foreground().ok().flatten()
    }

    /// Delivers a signal to the foreground process group on the Agent's
    /// behalf.
    ///
    /// # Errors
    ///
    /// Refuses when the person controls the terminal or it is not running.
    pub(crate) fn signal(&self, signal: &str) -> Result<i64, AgentTerminalError> {
        let terminal = crate::recover(&self.terminal);
        if terminal.closed || terminal.info.state != "running" {
            return Err(AgentTerminalError::new(
                AgentTerminalErrorCode::NotRunning,
                "The terminal is not running",
            ));
        }
        if terminal.info.control != "agent" {
            return Err(AgentTerminalError::new(
                AgentTerminalErrorCode::UserControl,
                "The user has taken over this terminal",
            ));
        }
        terminal
            .process
            .signal(signal)
            .map_err(|error| AgentTerminalError::new(AgentTerminalErrorCode::Unavailable, error))
    }

    /// Terminates the terminal and removes its sidebar tab while the
    /// Agent controls it.
    ///
    /// # Errors
    ///
    /// Refuses after the person takes over; the terminal then stays open
    /// for the person.
    pub(crate) fn close(&self) -> Result<(), AgentTerminalError> {
        let closed_already = {
            let terminal = crate::recover(&self.terminal);
            if terminal.closed {
                true
            } else if terminal.info.control != "agent" {
                return Err(AgentTerminalError::new(
                    AgentTerminalErrorCode::UserControl,
                    "The user has taken over this terminal",
                ));
            } else {
                false
            }
        };
        if closed_already {
            return Ok(());
        }
        self.browser
            .close_agent_terminal(&self.session_id, &self.id, &self.terminal);
        Ok(())
    }

    /// Gives a terminal up to the person without ending its process: the
    /// person controls it from then on and can no longer hand it back.
    pub(crate) fn release(&self) {
        let mut terminal = crate::recover(&self.terminal);
        if terminal.info.agent_released {
            return;
        }
        terminal.info.control = "user";
        terminal.info.agent_released = true;
        terminal.broadcast_state();
    }

    /// Ends a terminal the Agent controls, or gives up one the person took
    /// over (the dsh `closeOrRelease`).
    ///
    /// # Errors
    ///
    /// Returns a cleanup failure for a terminal the Agent controlled.
    pub(crate) fn close_or_release(&self) -> Result<(), String> {
        let info = self.info();
        if info.control != "agent" {
            self.release();
            return Ok(());
        }
        match self.close() {
            Ok(()) => Ok(()),
            Err(error) if error.code == AgentTerminalErrorCode::UserControl => {
                self.release();
                Ok(())
            }
            Err(error) => Err(error.message),
        }
    }
}

/// Whether the top-level shell owns the foreground (the dsh
/// `shellOwnsForeground`).
fn shell_owns_foreground(terminal: &BrowserTerminal) -> bool {
    match terminal.process.inspect_foreground() {
        Ok(Some(foreground)) => foreground.process_group_id == i64::from(terminal.process.pid()),
        Ok(None) | Err(_) => false,
    }
}

impl BrowserTerminals {
    /// Opens one Agent terminal in the Session's sidebar (the dsh
    /// `TerminalController.openForAgent`).
    ///
    /// # Errors
    ///
    /// The limit, title, identity, or spawn refusal text.
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the owners lock is the atomic capacity/insert boundary and the terminal lock is the cleanup snapshot"
    )]
    pub(crate) fn open_agent_terminal(
        self: &Arc<Self>,
        launch: AgentTerminalLaunch,
    ) -> Result<AgentTerminalHandle, String> {
        if !super::terminal_title_allowed(&launch.title) {
            return Err("Terminal title must contain 1–120 characters".to_owned());
        }
        let title = launch.title.trim();
        {
            let mut owners = crate::recover(&self.owners);
            let owner =
                owners
                    .entry(launch.session_id.clone())
                    .or_insert_with(|| super::OwnedSession {
                        terminals: std::collections::HashMap::new(),
                        closed_ids: std::collections::HashSet::new(),
                    });
            if owner.closed_ids.contains(&launch.id) {
                return Err("Terminal was closed in this Session".to_owned());
            }
            if owner.terminals.len() >= MAX_TERMINALS {
                return Err("Session terminal limit reached".to_owned());
            }
            let controlled = owner
                .terminals
                .values()
                .filter(|terminal| {
                    let terminal = crate::recover(terminal);
                    terminal.info.origin == "agent"
                        && terminal.info.control == "agent"
                        && terminal.info.state == "running"
                })
                .count();
            if controlled >= MAX_AGENT_TERMINALS {
                return Err("Session Agent terminal limit reached".to_owned());
            }
        }
        let process = super::spawn_browser_process(
            launch.argv,
            launch.cwd.clone(),
            launch.env,
            launch.rows,
            launch.cols,
            launch.max_read_bytes,
        )?;
        let terminal = Arc::new(Mutex::new(BrowserTerminal {
            process: Arc::clone(&process),
            info: WebTerminalInfo {
                id: launch.id.clone(),
                title: title.to_owned(),
                shell: launch.shell,
                cwd: launch.cwd,
                cols: launch.cols,
                rows: launch.rows,
                state: "running",
                exit_code: None,
                error: None,
                origin: "agent",
                control: "agent",
                agent_released: false,
                sandbox_mode: Some(launch.sandbox_mode),
            },
            controller: None,
            followers: std::collections::HashMap::new(),
            follower_bytes: std::collections::HashMap::new(),
            sequence: 0,
            history_file: launch.history_file,
            closed: false,
        }));
        {
            let mut owners = crate::recover(&self.owners);
            let Some(owner) = owners.get_mut(&launch.session_id) else {
                let mut terminal = crate::recover(&terminal);
                terminal.finish_process();
                return Err("Terminal was closed in this Session".to_owned());
            };
            if owner.closed_ids.contains(&launch.id) {
                let mut terminal = crate::recover(&terminal);
                terminal.finish_process();
                return Err("Terminal was closed in this Session".to_owned());
            }
            if owner.terminals.len() >= MAX_TERMINALS {
                let mut terminal = crate::recover(&terminal);
                terminal.finish_process();
                return Err("Session terminal limit reached".to_owned());
            }
            owner
                .terminals
                .insert(launch.id.clone(), Arc::clone(&terminal));
        }
        Ok(AgentTerminalHandle {
            browser: Arc::clone(self),
            session_id: launch.session_id,
            id: launch.id,
            terminal,
            process,
        })
    }

    /// Returns input control of a sidebar Agent terminal to its Agent (the
    /// dsh `TerminalController.handBack` Remote face).
    ///
    /// # Errors
    ///
    /// The unavailable refusal when the terminal is missing or closed.
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the terminal lock is the atomic hand-back/broadcast boundary"
    )]
    pub(crate) fn hand_back(
        &self,
        session_id: &str,
        identity: &str,
        confirmed: bool,
    ) -> Result<&'static str, BrowserFailure> {
        let Some(terminal) = self.terminal(session_id, identity) else {
            return Err(BrowserFailure::unavailable(
                "Terminal no longer exists in this Session",
            ));
        };
        let mut terminal = crate::recover(&terminal);
        terminal.refresh_state();
        if terminal.closed {
            return Err(BrowserFailure::unavailable(
                "Terminal was closed in this Session",
            ));
        }
        if terminal.info.origin != "agent" || terminal.info.agent_released {
            return Ok("unavailable");
        }
        if terminal.info.control == "agent" {
            return Ok("returned");
        }
        if !confirmed && !shell_owns_foreground(&terminal) {
            return Ok("needs-confirmation");
        }
        terminal.info.control = "agent";
        terminal.broadcast_state();
        Ok("returned")
    }

    /// Internal close used by the Agent handle: removes the exact terminal
    /// record, marks the close permanent, and terminates the process.
    fn close_agent_terminal(
        &self,
        session_id: &str,
        identity: &str,
        terminal: &Arc<Mutex<BrowserTerminal>>,
    ) {
        {
            let mut owners = crate::recover(&self.owners);
            if let Some(owner) = owners.get_mut(session_id) {
                owner.closed_ids.insert(identity.to_owned());
                if owner
                    .terminals
                    .get(identity)
                    .is_some_and(|current| Arc::ptr_eq(current, terminal))
                {
                    owner.terminals.remove(identity);
                }
            }
        }
        {
            let mut streams = crate::recover(&self.streams);
            streams.retain(|_, generation| {
                !(generation.session_id == session_id && generation.terminal_id == identity)
            });
        }
        let mut terminal = crate::recover(terminal);
        if !terminal.closed {
            terminal.finish_process();
        }
    }
}
