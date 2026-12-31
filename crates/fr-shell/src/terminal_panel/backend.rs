// Rust guideline compliant 2026-12-31
//! Terminal registry backend whose sessions are Agent terminals in the
//! Session's sidebar (the dsh
//! `terminal-panel/src/backend.ts`).

use std::sync::Arc;

use fr_sandbox::seam::{SandboxExecutionPolicy, SandboxMode, SandboxPolicy};

use crate::executors::SandboxConfine;
use crate::terminal_browser::{
    AgentTerminalLaunch, BrowserTerminals, TerminalShell, default_shell_profile, discover_shells,
    find_shell,
};
use crate::terminal_registry::{
    BackendSession, BackendSpawnError, BackendSpawnSpec, TerminalBackend,
};

use super::config::PanelConfig;
use super::session::{PanelSendOptions, PanelTerminalPolicy, PanelTerminalSession, startup};

/// Refusal for subagents, whose terminals would not appear where the user
/// is looking.
pub const SUBAGENT_REFUSAL: &str = "Subagents cannot open terminals because the user cannot see them; use bash for shell commands instead.";

/// The executable candidates the sidebar terminal shell selector accepts
/// (the dsh `shellCandidates` default).
const SHELL_CANDIDATES: [&str; 6] = ["zsh", "bash", "fish", "pwsh", "powershell", "cmd"];

/// Resolves the Session's working directory for a spawn without `cwd`.
pub(crate) type WorkingDirectory = Arc<dyn Fn(&str) -> Result<String, String> + Send + Sync>;

/// Tests whether the spawn owner is a subagent Session.
pub(crate) type SubagentCheck = Arc<dyn Fn(&str) -> Result<bool, String> + Send + Sync>;

/// Resolves a Session's standing sandbox policy (the dsh
/// `sandboxPolicy.resolve({session})`).
pub(crate) type PolicyResolver =
    Arc<dyn Fn(Option<&str>) -> Result<SandboxExecutionPolicy, String> + Send + Sync>;

/// Opens each registry session as a sidebar terminal under the Session's
/// sandbox policy.
pub(crate) struct PanelTerminalBackend {
    type_word: String,
    config: PanelConfig,
    browser: Arc<BrowserTerminals>,
    policy: PolicyResolver,
    confine: Arc<dyn SandboxConfine>,
    working_directory: WorkingDirectory,
    is_subagent: SubagentCheck,
}

impl std::fmt::Debug for PanelTerminalBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PanelTerminalBackend")
            .field("type", &self.type_word)
            .finish_non_exhaustive()
    }
}

impl PanelTerminalBackend {
    /// Assembles the backend over the validated config and shared seams.
    #[must_use]
    pub(crate) fn new(
        config: PanelConfig,
        browser: Arc<BrowserTerminals>,
        policy: PolicyResolver,
        confine: Arc<dyn SandboxConfine>,
        working_directory: WorkingDirectory,
        is_subagent: SubagentCheck,
    ) -> Self {
        Self {
            type_word: config.backend_type.clone(),
            config,
            browser,
            policy,
            confine,
            working_directory,
            is_subagent,
        }
    }

    /// Resolves the preferred shell among the discovered candidates, then
    /// the execution environment's default shell (the dsh `agentShell`).
    fn agent_shell(&self) -> Result<TerminalShell, String> {
        if !self.config.preferred_shells.is_empty() {
            let shells = discover_shells(&SHELL_CANDIDATES);
            for name in &self.config.preferred_shells {
                if let Some(shell) = find_shell(&shells, name) {
                    return Ok(shell);
                }
            }
        }
        default_shell_profile()
    }

    /// Wraps the shell argv under the confinement seam unless the policy
    /// is `danger-full-access` (the dsh `confine`).
    fn confined_argv(
        &self,
        argv: Vec<String>,
        policy: &SandboxExecutionPolicy,
    ) -> Result<Vec<String>, String> {
        if policy.mode == SandboxMode::DangerFullAccess {
            return Ok(argv);
        }
        let Some(confined) = SandboxPolicy::confine_from(policy) else {
            return Err(format!(
                "Agent terminals in sandbox mode \"{}\" require a sandbox provider in the execution environment",
                policy.mode.as_str()
            ));
        };
        self.confine
            .confine(&argv, &confined)
            .map(|confined| confined.argv)
            .map_err(|error| format!("terminal-panel: confinement failed: {error}"))
    }

    /// Builds the Agent terminal environment (the dsh `agentLaunch` env
    /// merge: request env, session id, and confined history overrides).
    fn agent_environment(
        &self,
        session_id: &str,
        terminal_id: &str,
        policy: &SandboxExecutionPolicy,
    ) -> (Vec<(String, String)>, Option<String>) {
        let mut env = crate::subprocess::scrubbed_parent_env();
        for (key, value) in &self.config.environment {
            env.insert(key.clone(), value.clone());
        }
        let term = env
            .get("TERM")
            .filter(|value| !value.is_empty() && value.as_str() != "dumb")
            .cloned()
            .unwrap_or_else(|| "xterm-256color".to_owned());
        env.insert("TERM".to_owned(), term);
        env.insert("FR_SESSION_ID".to_owned(), session_id.to_owned());
        let mut history_file = None;
        if cfg!(unix) && policy.mode != SandboxMode::DangerFullAccess {
            let keeps_history = policy.mode == SandboxMode::WorkspaceWrite;
            let path = format!("/tmp/fr-agent-history-{terminal_id}");
            env.insert(
                "HISTFILE".to_owned(),
                if keeps_history {
                    path.clone()
                } else {
                    String::new()
                },
            );
            if keeps_history {
                history_file = Some(path);
            }
        }
        (env.into_iter().collect(), history_file)
    }

    /// The backend spawn body (the dsh `PanelTerminalBackend.spawn`).
    fn spawn_session(
        &self,
        spec: &BackendSpawnSpec,
    ) -> Result<Arc<PanelTerminalSession>, BackendSpawnError> {
        let failure = |message: String| BackendSpawnError {
            message,
            cleanup: None,
        };
        if (self.is_subagent)(&spec.owner).map_err(failure)? {
            return Err(failure(SUBAGENT_REFUSAL.to_owned()));
        }
        let policy = (self.policy)(Some(&spec.owner)).map_err(failure)?;
        let title = spec.name.clone().unwrap_or_else(|| spec.session_id.clone());
        let trimmed = title.trim();
        if trimmed.is_empty() || title.len() > 120 {
            return Err(failure(
                "Terminal title must contain 1–120 characters".to_owned(),
            ));
        }
        let cwd = match &spec.cwd {
            Some(cwd) => cwd.clone(),
            None => (self.working_directory)(&spec.owner).map_err(failure)?,
        };
        let shell = self.agent_shell().map_err(failure)?;
        let mut argv = vec![shell.path.clone()];
        argv.extend(shell.args.iter().cloned());
        let argv = self.confined_argv(argv, &policy).map_err(failure)?;
        let terminal_id = uuid::Uuid::new_v4().to_string();
        let (env, history_file) = self.agent_environment(&spec.owner, &terminal_id, &policy);
        let terminal = self
            .browser
            .open_agent_terminal(AgentTerminalLaunch {
                id: terminal_id,
                session_id: spec.owner.clone(),
                title: title.clone(),
                cwd,
                cols: self.config.cols,
                rows: self.config.rows,
                shell,
                argv,
                env,
                sandbox_mode: policy.mode.as_str(),
                max_read_bytes: self.config.max_read_bytes,
                history_file,
            })
            .map_err(failure)?;
        let motd = match startup(
            &terminal,
            self.config.startup_silence_ms,
            self.config.startup_timeout_ms,
            self.config.probe_interval_ms,
            self.config.max_read_bytes,
        ) {
            Ok(motd) => motd,
            Err(error) => {
                return Err(match terminal.close_or_release() {
                    Ok(()) => BackendSpawnError {
                        message: error,
                        cleanup: None,
                    },
                    Err(cleanup) => BackendSpawnError {
                        message: error,
                        cleanup: Some(cleanup),
                    },
                });
            }
        };
        let launched = policy;
        let policy_resolver = Arc::clone(&self.policy);
        let owner = spec.owner.clone();
        let current = Arc::new(move || policy_resolver(Some(&owner)));
        let session = PanelTerminalSession::new(
            terminal,
            motd,
            PanelSendOptions {
                prompt_silence_ms: self.config.prompt_silence_ms,
                probe_interval_ms: self.config.probe_interval_ms,
                idle_silence_ms: self.config.idle_silence_ms,
                timeout_ms: self.config.timeout_ms,
                max_read_bytes: self.config.max_read_bytes,
            },
            PanelTerminalPolicy { launched, current },
        );
        Ok(Arc::new(session))
    }
}

impl TerminalBackend for PanelTerminalBackend {
    fn backend_type(&self) -> &str {
        &self.type_word
    }

    fn spawn(&self, spec: &BackendSpawnSpec) -> Result<Arc<dyn BackendSession>, BackendSpawnError> {
        self.spawn_session(spec).map(|session| session as _)
    }
}
