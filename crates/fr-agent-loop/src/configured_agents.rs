//! The config-driven agent startup (dsh `agent-loop/src/index.ts:392-466`).
//!
//! Parse the `agents` startup table, apply the launcher-owned identities,
//! validate the identity constraints before anything starts, and drive the
//! three startup arms on the activation's own thread with every failure
//! contained (1:1).
//!
//! The dsh carrier runs the arms as constructor-tracked promises on the
//! `AgentLoop` factory; the fr carrier runs them on one plugin-owned
//! startup thread (the 36e Q2a ruling) joined before `teardown` returns
//! (the v3 UB discipline).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};

/// One `agents` config entry (the dsh `Config.agents` row; kebab-case
/// config keys, the wire payload keys stay camelCase at the call site).
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct ConfiguredAgent {
    /// Stable config label used in logs and as the fresh combined-id
    /// prefix.
    pub id: String,
    /// Optional stable identity; remounts resume its materialized
    /// history, while first use creates it fresh.
    pub session_id: Option<String>,
    /// Provider route for created agents.
    pub provider: Option<String>,
    /// Model name for created agents.
    pub model: Option<String>,
    /// Adapter-owned reasoning effort for the selected route.
    pub reasoning_effort: Option<String>,
    /// Maximum output tokens per request.
    pub max_tokens: Option<u64>,
    /// Optional workspace for a fresh session.
    pub cwd: Option<String>,
    /// Persisted session to resume instead of creating a fresh session.
    pub resume_session_id: Option<String>,
}

/// The launcher-selected session identity (dsh `LauncherAgentIdentity`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct LauncherAgentIdentity {
    /// Exact session id to create fresh or resume.
    pub id: String,
    /// Resume existing persisted history instead of creating the session
    /// fresh.
    pub resume: bool,
}

/// The parsed startup table: the configured agents plus the optional
/// launcher-owned identity map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartupTable {
    /// The configured agent entries.
    pub agents: Vec<ConfiguredAgent>,
    /// The launcher identities keyed by the configured agent's `id`.
    pub launcher_identities: Option<HashMap<String, LauncherAgentIdentity>>,
}

/// Parses the startup table from the rail-validated plugin config (the
/// dsh `AgentLoop.Config` runtime shape).
///
/// # Errors
///
/// Returns the refusal when a row present in the rail-validated config
/// fails to decode (fail-closed; the rail and the decoder must agree).
pub fn parse(config: &serde_json::Value) -> Result<StartupTable, String> {
    let agents = match config.get("agents") {
        None | Some(serde_json::Value::Null) => Vec::new(),
        Some(value) => serde_json::from_value(value.clone())
            .map_err(|error| format!("agents row is invalid: {error}"))?,
    };
    let launcher_identities = match config.get("configured-agent-identities") {
        None | Some(serde_json::Value::Null) => None,
        Some(value) => Some(
            serde_json::from_value(value.clone())
                .map_err(|error| format!("configured-agent-identities row is invalid: {error}"))?,
        ),
    };
    Ok(StartupTable {
        agents,
        launcher_identities,
    })
}

/// Applies the launcher identities over the configured agents (dsh
/// `applyLauncherIdentities`, index.ts:287-300).
///
/// Every entry the launcher named loses both config identity keys and
/// gains the launcher-owned one; unmatched entries stay verbatim.
#[must_use]
pub fn apply_launcher_identities<S: std::hash::BuildHasher>(
    agents: Vec<ConfiguredAgent>,
    identities: &HashMap<String, LauncherAgentIdentity, S>,
) -> Vec<ConfiguredAgent> {
    agents
        .into_iter()
        .map(|agent| {
            let Some(identity) = identities.get(&agent.id) else {
                return agent;
            };
            let mut replaced = agent;
            replaced.session_id = None;
            replaced.resume_session_id = None;
            if identity.resume {
                replaced.resume_session_id = Some(identity.id.clone());
            } else {
                replaced.session_id = Some(identity.id.clone());
            }
            replaced
        })
        .collect()
}

/// Validates the identity constraints (dsh `validateConfiguredAgents`,
/// index.ts:323-338, both messages verbatim).
///
/// An empty `session-id` is unrepresentable in dsh (`z.string().min(1)`);
/// the fr rail has no length vocabulary, so the same refusal lands here
/// (fr-own message — the dsh schema rejects before the constructor runs).
///
/// # Errors
///
/// Returns the first refusal in entry order: the mutual-exclusion text,
/// the duplicate-identity text, or the empty exact-id text.
pub fn validate(agents: &[ConfiguredAgent]) -> Result<(), String> {
    let mut exact_identities: HashMap<&str, &str> = HashMap::new();
    for agent in agents {
        let has_resume_id = agent
            .resume_session_id
            .as_deref()
            .is_some_and(|id| !id.is_empty());
        if agent.session_id.is_some() && has_resume_id {
            return Err(format!(
                "agent \"{}\": sessionId and resumeSessionId are mutually exclusive",
                agent.id
            ));
        }
        let exact_identity = if has_resume_id {
            agent.resume_session_id.as_deref()
        } else {
            agent.session_id.as_deref()
        };
        let Some(exact_identity) = exact_identity else {
            continue;
        };
        if exact_identity.is_empty() {
            return Err(format!(
                "agent \"{}\": session-id must be a non-empty string",
                agent.id
            ));
        }
        if let Some(first_id) = exact_identities.get(exact_identity) {
            return Err(format!(
                "agents \"{first_id}\" and \"{}\" use duplicate exact session identity \"{exact_identity}\"",
                agent.id
            ));
        }
        exact_identities.insert(exact_identity, agent.id.as_str());
    }
    Ok(())
}

/// The startup gate: the teardown stop flag plus the drain-wait condvar.
///
/// Registry-removal paths notify the condvar; teardown sets the flag and
/// wakes every waiter (the dsh `FactoryOwnership.waitWhileActive` race).
#[derive(Debug, Default)]
pub struct StartupGate {
    /// Set once the activation's teardown begins.
    stopped: AtomicBool,
    /// The condvar's predicate lock.
    lock: Mutex<()>,
    /// The drain-wait wake source.
    condvar: Condvar,
}

impl StartupGate {
    /// Marks the gate stopped and wakes every waiter.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.condvar.notify_all();
    }

    /// Whether the activation's teardown began.
    #[must_use]
    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    /// Wakes every drain waiter (a registry removal happened).
    pub fn notify_release(&self) {
        self.condvar.notify_all();
    }

    /// Parks until `released` holds or the gate stops; returns `false`
    /// when stopped, so the startup loop abandons the remaining entries
    /// (the dsh `waitWhileActive` race).
    ///
    /// # Panics
    ///
    /// Panics if the gate lock is poisoned (a holder panicked).
    pub fn wait_until(&self, mut released: impl FnMut() -> bool) -> bool {
        let mut guard = self
            .lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            if self.is_stopped() {
                return false;
            }
            if released() {
                return true;
            }
            guard = self
                .condvar
                .wait(guard)
                .expect("startup gate lock poisoned");
        }
    }
}

/// One lifecycle call the startup arms drive (the wire payload fields in
/// struct form; the camelCase encoding happens at the call site).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfiguredCall {
    /// The shared agent/session identity.
    pub session_id: String,
    /// The fresh-session workspace (create arm only).
    pub cwd: Option<String>,
    /// Provider route for created agents.
    pub provider: Option<String>,
    /// Model name for created agents.
    pub model: Option<String>,
    /// Adapter-owned reasoning effort.
    pub reasoning_effort: Option<String>,
    /// Maximum output tokens per request.
    pub max_tokens: Option<u64>,
}

impl ConfiguredCall {
    /// Builds the call for one entry under the given identity; the cwd
    /// rides the create arm only (the dsh `meta` argument).
    #[must_use]
    pub fn for_agent(agent: &ConfiguredAgent, session_id: String, with_cwd: bool) -> Self {
        Self {
            session_id,
            cwd: if with_cwd { agent.cwd.clone() } else { None },
            provider: agent.provider.clone(),
            model: agent.model.clone(),
            reasoning_effort: agent.reasoning_effort.clone(),
            max_tokens: agent.max_tokens,
        }
    }
}

/// One contained startup failure report (dsh
/// `reportConfiguredStartupFailure`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailureReport {
    /// The entry's config `id`.
    pub config_id: String,
    /// `restore` or `resume` (the dsh action words).
    pub action: &'static str,
    /// The exact identity the arm operated on.
    pub session_id: String,
    /// The failure text (the dsh `errorChain` position).
    pub error: String,
}

/// The lifecycle surface the startup arms drive.
///
/// The parent CREATE/RESUME path, the persistence presence probe, the
/// drain wait, and the failure report. The seam the scripted tests
/// drive; the production impl lives in `plugin_shell`.
pub trait LifecycleDriver {
    /// Whether the session-persistence face is present (the dsh
    /// `ctx.get('sessionPersistence')` check).
    fn persistence_present(&self) -> bool;
    /// Creates the agent/session fresh under the call's identity.
    ///
    /// # Errors
    ///
    /// Returns the lifecycle refusal text.
    fn create(&self, call: &ConfiguredCall) -> Result<(), String>;
    /// Resumes the persisted session named by the call.
    ///
    /// # Errors
    ///
    /// Returns the lifecycle refusal text.
    fn resume(&self, call: &ConfiguredCall) -> Result<(), String>;
    /// Parks until the exact identity drains out of the realm registry;
    /// `false` means teardown began and the startup loop must stop.
    fn wait_draining(&self, session_id: &str) -> bool;
    /// Reports one contained startup failure (warn plus the
    /// `agent-loop/config-start-failed` event); suppressed once teardown
    /// began.
    fn report_failure(&self, report: &FailureReport);
}

/// Whether the resume refusal is the absent-session one (the dsh
/// `error instanceof SessionPersistenceNotFoundError` arm).
///
/// Matches the persistence face's verbatim `session "<id>" not found`
/// text inside the propagated error chain.
#[must_use]
pub fn is_not_found(error: &str, session_id: &str) -> bool {
    error.contains(&format!("session \"{session_id}\" not found"))
}

/// Runs the startup table on the calling thread (the startup-thread
/// body).
///
/// Per entry, the three dsh arms (index.ts:392-421) with every failure
/// contained through `report_failure`. The loop stops early when
/// `wait_draining` reports teardown.
pub fn run_startup(agents: &[ConfiguredAgent], driver: &impl LifecycleDriver) {
    for agent in agents {
        let has_resume_id = agent
            .resume_session_id
            .as_deref()
            .is_some_and(|id| !id.is_empty());
        if has_resume_id {
            let target = agent.resume_session_id.clone().unwrap_or_default();
            let call = ConfiguredCall::for_agent(agent, target, false);
            if let Err(error) = driver.resume(&call) {
                driver.report_failure(&FailureReport {
                    config_id: agent.id.clone(),
                    action: "resume",
                    session_id: call.session_id.clone(),
                    error,
                });
            }
            continue;
        }
        let exact = agent
            .session_id
            .clone()
            .filter(|identity| !identity.is_empty());
        let configured_id = exact
            .clone()
            .unwrap_or_else(|| format!("{}-session-{}", agent.id, uuid::Uuid::new_v4()));
        let call = ConfiguredCall::for_agent(agent, configured_id, true);
        let restored = exact.is_some() && driver.persistence_present();
        if !restored {
            if let Err(error) = driver.create(&call) {
                driver.report_failure(&FailureReport {
                    config_id: agent.id.clone(),
                    action: "restore",
                    session_id: call.session_id.clone(),
                    error,
                });
            }
            continue;
        }
        let exact_id = exact.unwrap_or_default();
        if !driver.wait_draining(&exact_id) {
            break;
        }
        match driver.resume(&call) {
            Ok(()) => {}
            Err(error) if is_not_found(&error, &exact_id) => {
                if let Err(create_error) = driver.create(&call) {
                    driver.report_failure(&FailureReport {
                        config_id: agent.id.clone(),
                        action: "restore",
                        session_id: call.session_id.clone(),
                        error: create_error,
                    });
                }
            }
            Err(error) => driver.report_failure(&FailureReport {
                config_id: agent.id.clone(),
                action: "restore",
                session_id: call.session_id.clone(),
                error,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ConfiguredAgent, ConfiguredCall, FailureReport, LauncherAgentIdentity,
        apply_launcher_identities, is_not_found, parse, run_startup, validate,
    };
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// Builds one minimal entry with the given id.
    fn entry(id: &str) -> ConfiguredAgent {
        ConfiguredAgent {
            id: id.to_owned(),
            session_id: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            max_tokens: None,
            cwd: None,
            resume_session_id: None,
        }
    }

    /// The scripted lifecycle driver: canned answers plus an ordered log
    /// of every call.
    #[derive(Default)]
    struct ScriptedDriver {
        log: Mutex<Vec<String>>,
        calls: Mutex<Vec<ConfiguredCall>>,
        persistence: bool,
        resume_error: Option<String>,
        create_error: Option<String>,
        occupied: Mutex<Vec<String>>,
    }

    impl ScriptedDriver {
        fn with_persistence() -> Self {
            Self {
                persistence: true,
                ..Self::default()
            }
        }
    }

    impl super::LifecycleDriver for ScriptedDriver {
        fn persistence_present(&self) -> bool {
            self.log
                .lock()
                .expect("log lock")
                .push("persistence?".to_owned());
            self.persistence
        }

        fn create(&self, call: &ConfiguredCall) -> Result<(), String> {
            self.log
                .lock()
                .expect("log lock")
                .push(format!("create {}", call.session_id));
            self.calls.lock().expect("calls lock").push(call.clone());
            self.create_error.clone().map_or(Ok(()), Err)
        }

        fn resume(&self, call: &ConfiguredCall) -> Result<(), String> {
            self.log
                .lock()
                .expect("log lock")
                .push(format!("resume {}", call.session_id));
            self.calls.lock().expect("calls lock").push(call.clone());
            self.resume_error.clone().map_or(Ok(()), Err)
        }

        fn wait_draining(&self, session_id: &str) -> bool {
            self.log
                .lock()
                .expect("log lock")
                .push(format!("wait {session_id}"));
            !self
                .occupied
                .lock()
                .expect("occupied lock")
                .contains(&session_id.to_owned())
        }

        fn report_failure(&self, report: &FailureReport) {
            self.log
                .lock()
                .expect("log lock")
                .push(format!("failure {} {}", report.action, report.session_id));
        }
    }

    #[test]
    fn parse_reads_the_agents_row_and_the_identity_map() {
        let config = serde_json::json!({
            "agents": [{
                "id": "worker",
                "session-id": "exact-1",
                "provider": "deepseek-official",
                "model": "deepseek-flash",
                "reasoning-effort": "high",
                "max-tokens": 8192,
                "cwd": "/tmp/w",
                "resume-session-id": "other"
            }],
            "configured-agent-identities": {"worker": {"id": "exact-9", "resume": true}}
        });
        let table = parse(&config).expect("the rail-shaped config parses");
        assert_eq!(table.agents.len(), 1);
        assert_eq!(table.agents[0].id, "worker");
        assert_eq!(table.agents[0].session_id.as_deref(), Some("exact-1"));
        assert_eq!(table.agents[0].max_tokens, Some(8192));
        let identities = table.launcher_identities.expect("the identity map");
        assert_eq!(identities["worker"].id, "exact-9");
        assert!(identities["worker"].resume);
        assert_eq!(
            parse(&serde_json::json!({})).expect("empty config").agents,
            Vec::new()
        );
    }

    #[test]
    fn validate_rejects_conflicting_and_duplicate_identities() {
        let mut conflicting = entry("a");
        conflicting.session_id = Some("exact-1".to_owned());
        conflicting.resume_session_id = Some("exact-2".to_owned());
        assert_eq!(
            validate(&[conflicting]),
            Err("agent \"a\": sessionId and resumeSessionId are mutually exclusive".to_owned())
        );
        let mut first = entry("a");
        first.session_id = Some("exact-1".to_owned());
        let mut second = entry("b");
        second.session_id = Some("exact-1".to_owned());
        assert_eq!(
            validate(&[first, second]),
            Err(
                "agents \"a\" and \"b\" use duplicate exact session identity \"exact-1\""
                    .to_owned()
            )
        );
        let mut empty = entry("a");
        empty.session_id = Some(String::new());
        assert!(
            validate(&[empty]).is_err(),
            "an empty exact id is unrepresentable in dsh"
        );
        let mut resume_arm = entry("a");
        resume_arm.resume_session_id = Some("exact-1".to_owned());
        let mut create_arm = entry("b");
        create_arm.session_id = Some("exact-2".to_owned());
        assert_eq!(validate(&[resume_arm, create_arm]), Ok(()));
    }

    #[test]
    fn launcher_identities_replace_named_entries_only() {
        let mut named = entry("worker");
        named.session_id = Some("config-exact".to_owned());
        named.resume_session_id = None;
        let unnamed = entry("keeper");
        let identities = HashMap::from([(
            "worker".to_owned(),
            LauncherAgentIdentity {
                id: "launcher-exact".to_owned(),
                resume: true,
            },
        )]);
        let applied = apply_launcher_identities(vec![named, unnamed], &identities);
        assert_eq!(applied[0].session_id, None);
        assert_eq!(
            applied[0].resume_session_id.as_deref(),
            Some("launcher-exact")
        );
        assert_eq!(applied[1].id, "keeper");
        assert_eq!(applied[1].session_id, None);
        assert_eq!(applied[1].resume_session_id, None);
    }

    #[test]
    fn startup_creates_a_fresh_combined_id() {
        let mut agent = entry("worker");
        agent.provider = Some("deepseek-official".to_owned());
        agent.model = Some("deepseek-flash".to_owned());
        agent.reasoning_effort = Some("high".to_owned());
        agent.max_tokens = Some(8192);
        agent.cwd = Some("/tmp/w".to_owned());
        let driver = ScriptedDriver::default();
        run_startup(&[agent], &driver);
        let log = driver.log.lock().expect("log lock").clone();
        assert_eq!(
            log.len(),
            1,
            "no exact id means no persistence probe and a direct create: {log:?}"
        );
        let created = log[0].strip_prefix("create ").expect("create call");
        let (label, uuid_part) = created
            .rsplit_once("-session-")
            .expect("the combined id shape");
        assert_eq!(label, "worker");
        let uuid = uuid::Uuid::parse_str(uuid_part).expect("a uuid suffix");
        assert_eq!(uuid.get_version(), Some(uuid::Version::Random));
        let calls = driver.calls.lock().expect("calls lock");
        assert_eq!(calls[0].provider.as_deref(), Some("deepseek-official"));
        assert_eq!(calls[0].model.as_deref(), Some("deepseek-flash"));
        assert_eq!(calls[0].reasoning_effort.as_deref(), Some("high"));
        assert_eq!(calls[0].max_tokens, Some(8192));
        assert_eq!(calls[0].cwd.as_deref(), Some("/tmp/w"));
    }

    #[test]
    fn startup_restores_an_exact_id_first() {
        let mut agent = entry("worker");
        agent.session_id = Some("exact-1".to_owned());
        let driver = ScriptedDriver::with_persistence();
        run_startup(&[agent], &driver);
        let log = driver.log.lock().expect("log lock").clone();
        assert_eq!(
            log,
            vec!["persistence?", "wait exact-1", "resume exact-1"],
            "the restore arm probes, waits, and resumes without creating: {log:?}"
        );
    }

    #[test]
    fn startup_falls_back_to_create_only_on_not_found() {
        let mut agent = entry("worker");
        agent.session_id = Some("exact-1".to_owned());
        let driver = ScriptedDriver {
            resume_error: Some(
                "session realm lifecycle failed: session resume failed: session \"exact-1\" not found"
                    .to_owned(),
            ),
            ..ScriptedDriver::with_persistence()
        };
        run_startup(&[agent.clone()], &driver);
        let log = driver.log.lock().expect("log lock").clone();
        assert_eq!(
            log,
            vec![
                "persistence?",
                "wait exact-1",
                "resume exact-1",
                "create exact-1"
            ],
            "only the absent-session refusal falls back: {log:?}"
        );
        let driver = ScriptedDriver {
            resume_error: Some("session realm lifecycle failed: lease held".to_owned()),
            ..ScriptedDriver::with_persistence()
        };
        run_startup(&[agent], &driver);
        let log = driver.log.lock().expect("log lock").clone();
        assert_eq!(
            log,
            vec![
                "persistence?",
                "wait exact-1",
                "resume exact-1",
                "failure restore exact-1"
            ],
            "a non-NotFound restore error stays loud and contained: {log:?}"
        );
    }

    #[test]
    fn startup_resumes_the_persisted_target_and_contains_a_missing_one() {
        let mut agent = entry("worker");
        agent.resume_session_id = Some("persisted-1".to_owned());
        let driver = ScriptedDriver::default();
        run_startup(&[agent.clone()], &driver);
        let log = driver.log.lock().expect("log lock").clone();
        assert_eq!(
            log,
            vec!["resume persisted-1"],
            "the resume arm never probes persistence or creates: {log:?}"
        );
        let calls = driver.calls.lock().expect("calls lock");
        assert_eq!(calls[0].cwd, None, "the cwd rides the create arm only");
        let driver = ScriptedDriver {
            resume_error: Some("session \"persisted-1\" not found".to_owned()),
            ..ScriptedDriver::default()
        };
        run_startup(&[agent], &driver);
        let log = driver.log.lock().expect("log lock").clone();
        assert_eq!(
            log,
            vec!["resume persisted-1", "failure resume persisted-1"],
            "a missing resume target is contained: {log:?}"
        );
    }

    #[test]
    fn startup_waits_for_a_draining_exact_identity() {
        let mut agent = entry("worker");
        agent.session_id = Some("exact-1".to_owned());
        let driver = ScriptedDriver {
            occupied: Mutex::new(vec!["exact-1".to_owned()]),
            ..ScriptedDriver::with_persistence()
        };
        run_startup(&[agent], &driver);
        let log = driver.log.lock().expect("log lock").clone();
        assert!(
            !log.iter().any(|line| line.starts_with("resume")),
            "the arm never reaches the lifecycle while the identity drains: {log:?}"
        );
        assert_eq!(log.last().map(String::as_str), Some("wait exact-1"));
    }

    #[test]
    fn not_found_matching_pins_the_verbatim_absent_text() {
        assert!(is_not_found(
            "session realm lifecycle failed: session resume failed: session \"exact-1\" not found",
            "exact-1"
        ));
        assert!(!is_not_found("session \"exact-10\" not found", "exact-1"));
        assert!(!is_not_found("lease held", "exact-1"));
    }
}
