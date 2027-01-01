// Rust guideline compliant 2026-10-29
//! The sandbox POLICY home (dsh `sandbox-policy/src/index.ts` +
//! `session-mode.ts`).
//!
//! The single owner of the deployment's sandbox fallbacks plus
//! per-session resolution: the file-effect mode, the `workspace-write`
//! root, and the override kit (the `sandbox/mode` event, its fold, and
//! its meaning — the last logged mode is the session's override, folded
//! by the `sandboxMode` projection unit registered through
//! `'session-projections'`).
//!
//! Enforcing filesystem, one-shot bash, and terminal backends read the
//! SAME resolved policy here. The context describes that policy without
//! inventorying capabilities, while each backend retains its own
//! enforcement dialect and each tool owns its operation-specific denial
//! and escalation guidance.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

use crate::seam::SandboxExecutionPolicy;
use crate::seam::SandboxMode;

/// The session log event this home owns (dsh `sandbox/mode`): log-only (the `approval/*` precedent — durable and replayable, never in the model transcript).
///
/// `source: "delegation"` marks an override seeded
/// into a child; an absent source is a runtime switch.
pub const SANDBOX_MODE_EVENT: &str = "sandbox/mode";

/// Preserves execution-world spelling; enforcing providers resolve
/// filesystem identity on their host (dsh `resolveWorkspaceRoot`).
fn resolve_workspace_root(path: &str) -> Result<String, String> {
    if !std::path::Path::new(path).is_absolute() {
        return Err(
            "sandbox-policy: workspace root must be an absolute execution-world path".to_owned(),
        );
    }
    Ok(path.to_owned())
}

/// Plugin config: the deployment's sandbox default (dsh `Config`).
///
/// All
/// optional — [`PolicyConfig::default`] supplies the schema defaults
/// (`read-only` is the fail-safe default; a deployment that wants a
/// workspace-writable agent opts in explicitly through the assembly
/// layer's `FR_PERMISSION_MODE` expression). The runner choice is NOT
/// here (it is the confinement seam's config), nor is any per-family
/// knob: this is the one shared policy home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyConfig {
    /// File-sandbox mode a session starts from (plugin schema default:
    /// `read-only`).
    pub mode: SandboxMode,
    /// Absolute fallback root for agentless calls and sessions without a
    /// cwd; `None` resolves to the process cwd at construction (dsh has
    /// no schema default — the fallback is real branching, resolved
    /// absolute either way).
    pub workspace_root: Option<String>,
    /// Extra physical absolute directories `workspace-write` may also
    /// write under (dsh `additionalWritableRoots`, execution-world spelling).
    pub additional_writable_roots: Option<Vec<String>>,
}

impl Default for PolicyConfig {
    fn default() -> Self {
        Self {
            mode: SandboxMode::ReadOnly,
            workspace_root: None,
            additional_writable_roots: None,
        }
    }
}

/// The calling session's policy facts, pre-folded by the reader (the
/// shell's self-read judgment: the session log's header cwd plus the
/// folded `sandbox/mode` override).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionFacts {
    /// The session's immutable cwd — its workspace-write boundary.
    pub cwd: Option<String>,
    /// The last logged `sandbox/mode` override, if the log carries one.
    pub override_mode: Option<SandboxMode>,
}

/// Inputs that select the sandbox policy for one capability call (dsh
/// `SandboxPolicyRequest`).
#[derive(Debug, Clone, Default)]
pub struct ResolveRequest {
    /// The calling session's facts; its immutable cwd becomes the
    /// workspace boundary.
    pub session: Option<(String, SessionFacts)>,
    /// Explicit approved mode override, which outranks session policy.
    pub mode: Option<SandboxMode>,
}

/// Validates and detaches the configured/registered extra writable
/// directories (the dsh `resolveAdditionalWritableRoots`): absolute
/// execution-world paths without NUL bytes, deduplicated in order.
fn resolve_additional_writable_roots(roots: &[String]) -> Result<Option<Vec<String>>, String> {
    if roots.is_empty() {
        return Ok(None);
    }
    let mut resolved: Vec<String> = Vec::with_capacity(roots.len());
    for root in roots {
        if !std::path::Path::new(root).is_absolute() || root.contains('\0') {
            return Err(
                "sandbox-policy: writable directories must be absolute execution-world paths without NUL bytes"
                    .to_owned(),
            );
        }
        if !resolved.contains(root) {
            resolved.push(root.clone());
        }
    }
    Ok(Some(resolved))
}

/// The sandbox-policy service's domain state (dsh
/// `SandboxPolicyService`): the deployment default mode, the absolute
/// `workspace-write` fallback root, and the runtime writable-root
/// registrations.
#[derive(Debug)]
pub struct PolicyHome {
    /// The deployment default mode — the fallback beneath a session
    /// override.
    pub default_mode: SandboxMode,
    /// The absolute `workspace-write` fallback root for calls without a
    /// session cwd.
    pub workspace_root: String,
    /// The frozen extra writable directories shared by every resolved
    /// policy, or `None` for none.
    pub additional_writable_roots: Option<Vec<String>>,
    /// Runtime-only per-Session writable-root registrations.
    registrations: Mutex<HashMap<String, Vec<(u64, String)>>>,
    /// The next registration token.
    next_token: AtomicU64,
}

impl PolicyHome {
    /// Builds the home from plugin config, resolving the fallback root
    /// to the process cwd when the config omits it (dsh resolves
    /// `process.cwd()` in the constructor so the stored root is always
    /// absolute regardless of how it was supplied).
    ///
    /// # Errors
    ///
    /// Returns the verbatim dsh refusal when a configured root is not an
    /// absolute execution-world path, or the process cwd is unavailable.
    pub fn new(config: &PolicyConfig) -> Result<Self, String> {
        let configured = config.workspace_root.as_deref();
        let root = match configured {
            Some(root) => resolve_workspace_root(root)?,
            None => std::env::current_dir()
                .map_err(|error| format!("sandbox-policy: workspace root fell back to the process cwd, which is unavailable: {error}"))?
                .to_string_lossy()
                .into_owned(),
        };
        let additional = resolve_additional_writable_roots(
            config.additional_writable_roots.as_deref().unwrap_or(&[]),
        )?;
        Ok(Self {
            default_mode: config.mode,
            workspace_root: root,
            additional_writable_roots: additional,
            registrations: Mutex::new(HashMap::new()),
            next_token: AtomicU64::new(1),
        })
    }

    /// Resolves the complete policy for one capability call (dsh
    /// `resolve`): an approved explicit mode outranks the session's last
    /// `sandbox/mode` event, which outranks the deployment default. A
    /// session cwd is its workspace-write boundary; the configured root
    /// is the fallback for agentless calls and sessions without a cwd.
    ///
    /// # Errors
    ///
    /// Returns the workspace-root refusal when the session cwd is not an
    /// absolute execution-world path.
    pub fn resolve(&self, request: &ResolveRequest) -> Result<SandboxExecutionPolicy, String> {
        let (session_id, facts) = match &request.session {
            Some((id, facts)) => (Some(id.as_str()), Some(facts)),
            None => (None, None),
        };
        let mode = request
            .mode
            .or_else(|| facts.and_then(|facts| facts.override_mode))
            .unwrap_or(self.default_mode);
        let workspace_root = match facts.and_then(|facts| facts.cwd.as_deref()) {
            Some(cwd) => resolve_workspace_root(cwd)?,
            None => self.workspace_root.clone(),
        };
        let mut extra: Vec<String> = self.additional_writable_roots.clone().unwrap_or_default();
        if let Some(session_id) = session_id {
            let registrations = self
                .registrations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(entries) = registrations.get(session_id) {
                for (_, directory) in entries {
                    if !extra.contains(directory) {
                        extra.push(directory.clone());
                    }
                }
            }
        }
        let additional_writable_roots = resolve_additional_writable_roots(&extra)?;
        if mode == SandboxMode::WorkspaceWrite {
            let _ = crate::roots::workspace_writable_roots(
                mode,
                &workspace_root,
                additional_writable_roots.as_deref().unwrap_or(&[]),
            )?;
        }
        Ok(SandboxExecutionPolicy {
            mode,
            workspace_root,
            session_id: session_id.map(str::to_owned),
            additional_writable_roots,
        })
    }

    /// Permits writes under one directory for this Session's future
    /// workspace-write operations (the dsh
    /// `sandboxPolicy.registerWritableRoot`). The grant is runtime-only.
    ///
    /// # Errors
    ///
    /// The dsh validation text when the directory is not an absolute
    /// execution-world path.
    pub fn register_writable_root(&self, session: &str, directory: &str) -> Result<u64, String> {
        resolve_additional_writable_roots(&[directory.to_owned()])?;
        let token = self.next_token.fetch_add(1, Ordering::SeqCst);
        let mut registrations = self
            .registrations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        registrations
            .entry(session.to_owned())
            .or_default()
            .push((token, directory.to_owned()));
        drop(registrations);
        Ok(token)
    }

    /// Releases one writable-root registration (the dsh registration
    /// disposer); answers whether a registration was removed.
    pub fn unregister_writable_root(&self, token: u64) -> bool {
        let mut registrations = self
            .registrations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut removed = false;
        registrations.retain(|_, entries| {
            let before = entries.len();
            entries.retain(|(candidate, _)| *candidate != token);
            removed |= entries.len() != before;
            !entries.is_empty()
        });
        removed
    }
}

/// Renders the policy without claiming which capabilities are mounted
/// (dsh `renderPolicyContext`, all three segments verbatim).
#[must_use]
pub fn render_policy_context(policy: &SandboxExecutionPolicy) -> String {
    match policy.mode {
        SandboxMode::ReadOnly => "Current FR file policy: read-only. Any available operation \
enforced by the FR file sandbox cannot modify files in the standing mode. Do not refuse a \
required modification from this policy alone: try an available tool normally and follow any \
denial and escalation guidance it returns."
            .to_owned(),
        SandboxMode::WorkspaceWrite => {
            let root = serde_json::to_string(&policy.workspace_root)
                .unwrap_or_else(|_| policy.workspace_root.clone());
            let extra = policy.additional_writable_roots.as_ref().map_or_else(
                String::new,
                |additional| {
                    let listed = serde_json::to_string(additional).unwrap_or_default();
                    format!(
                        " Additional writable directories: {listed}. On Windows, these additional grants apply to file tools only, not sandboxed processes."
                    )
                },
            );
            format!(
                "Current FR file policy: workspace-write. Any available operation enforced by \
the FR file sandbox may modify files under the session workspace: {root}.{extra} Some platform \
temporary areas may also be writable."
            )
        }
        SandboxMode::DangerFullAccess => "Current FR file policy: danger-full-access. The FR \
file sandbox does not restrict file modifications by available operations."
            .to_owned(),
    }
}

/// Folds the session log into the `sandboxMode` projection state (dsh
/// `init: () => null` + `apply`): the last `sandbox/mode` event's mode,
/// or `None` before one (the deployment default applies at resolve
/// time).
///
/// # Errors
///
/// Fails closed on a `sandbox/mode` event whose data is not the typed
/// shape (the fr structural difference over dsh's typed union, the
/// `fr-permission-presets` fold precedent).
pub fn fold_sandbox_mode(events: &[Value]) -> Result<Option<SandboxMode>, String> {
    fold_sandbox_mode_from(None, None, events)
}

/// Folds a stored checkpoint seed plus the events after its watermark.
///
/// The seeded-tail face (REQ-FR-SESSION-23): a `null` seed starts from
/// the unit default (`None`); a malformed seed falls back to the default.
///
/// # Errors
///
/// Fails closed on a `sandbox/mode` event whose data is not the typed
/// shape.
pub fn fold_sandbox_mode_from(
    seed: Option<&Value>,
    from_seq: Option<i64>,
    events: &[Value],
) -> Result<Option<SandboxMode>, String> {
    let mut state: Option<SandboxMode> = match seed {
        Some(Value::String(word)) => SandboxMode::parse(word),
        _ => None,
    };
    for event in events {
        if from_seq.is_some_and(|from| {
            event
                .get("seq")
                .and_then(Value::as_i64)
                .is_some_and(|seq| seq <= from)
        }) {
            continue;
        }
        if event.get("type").and_then(Value::as_str) != Some(SANDBOX_MODE_EVENT) {
            continue;
        }
        let word = event
            .pointer("/data/mode")
            .and_then(Value::as_str)
            .ok_or_else(|| "sandbox: sandbox/mode event carries no mode word".to_owned())?;
        state = Some(SandboxMode::parse(word).ok_or_else(|| {
            format!("sandbox: sandbox/mode event carries an invalid mode word \"{word}\"")
        })?);
    }
    Ok(state)
}

/// The wire data one `sandbox/mode` append carries for a runtime switch
/// (dsh `setSandboxMode` — the switch IS its event; `delegation` seeding
/// adds its source at the delegation site).
#[must_use]
pub fn sandbox_mode_event_data(mode: SandboxMode) -> Value {
    serde_json::json!({ "mode": mode.as_str() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn facts(cwd: Option<&str>, mode: Option<SandboxMode>) -> (String, SessionFacts) {
        (
            "s1".to_owned(),
            SessionFacts {
                cwd: cwd.map(str::to_owned),
                override_mode: mode,
            },
        )
    }

    #[test]
    fn non_absolute_roots_refuse_verbatim() {
        assert_eq!(
            resolve_workspace_root("relative/path").unwrap_err(),
            "sandbox-policy: workspace root must be an absolute execution-world path"
        );
    }

    #[test]
    fn fold_from_seeds_and_skips_the_checkpoint_prefix() {
        let events = vec![
            serde_json::json!({
                "type": "sandbox/mode", "seq": 1, "data": {"mode": "workspace-write"},
            }),
            serde_json::json!({
                "type": "sandbox/mode", "seq": 2, "data": {"mode": "danger-full-access"},
            }),
        ];
        assert_eq!(
            fold_sandbox_mode_from(Some(&serde_json::json!("read-only")), Some(1), &events)
                .expect("seeded tail"),
            Some(SandboxMode::DangerFullAccess)
        );
        assert_eq!(
            fold_sandbox_mode_from(Some(&serde_json::json!("read-only")), Some(2), &events)
                .expect("empty tail"),
            Some(SandboxMode::ReadOnly),
            "the seed survives an empty tail"
        );
        assert_eq!(
            fold_sandbox_mode_from(None, Some(1), &events).expect("tail"),
            Some(SandboxMode::DangerFullAccess)
        );
    }

    #[test]
    fn resolution_ladders_request_over_session_over_default() {
        let home = PolicyHome::new(&PolicyConfig {
            mode: SandboxMode::ReadOnly,
            workspace_root: Some("/fallback".to_owned()),
            additional_writable_roots: None,
        })
        .expect("home");
        // Agentless: the deployment default and fallback root, no session id.
        assert_eq!(
            home.resolve(&ResolveRequest::default()).expect("bare"),
            SandboxExecutionPolicy {
                mode: SandboxMode::ReadOnly,
                workspace_root: "/fallback".to_owned(),
                session_id: None,
                additional_writable_roots: None,
            }
        );
        // Session override outranks the default; the session cwd wins the
        // root and the session id rides along.
        assert_eq!(
            home.resolve(&ResolveRequest {
                session: Some(facts(Some("/ws"), Some(SandboxMode::WorkspaceWrite))),
                mode: None,
            })
            .expect("session"),
            SandboxExecutionPolicy {
                mode: SandboxMode::WorkspaceWrite,
                workspace_root: "/ws".to_owned(),
                session_id: Some("s1".to_owned()),
                additional_writable_roots: None,
            }
        );
        // An approved explicit mode outranks the session override.
        assert_eq!(
            home.resolve(&ResolveRequest {
                session: Some(facts(Some("/ws"), Some(SandboxMode::WorkspaceWrite))),
                mode: Some(SandboxMode::DangerFullAccess),
            })
            .expect("request"),
            SandboxExecutionPolicy {
                mode: SandboxMode::DangerFullAccess,
                workspace_root: "/ws".to_owned(),
                session_id: Some("s1".to_owned()),
                additional_writable_roots: None,
            }
        );
        // A session without a cwd falls back to the configured root.
        assert_eq!(
            home.resolve(&ResolveRequest {
                session: Some(facts(None, None)),
                mode: None
            })
            .expect("cwdless"),
            SandboxExecutionPolicy {
                mode: SandboxMode::ReadOnly,
                workspace_root: "/fallback".to_owned(),
                session_id: Some("s1".to_owned()),
                additional_writable_roots: None,
            }
        );
        // A relative session cwd refuses (the verbatim guard).
        assert_eq!(
            home.resolve(&ResolveRequest {
                session: Some(facts(Some("rel"), None)),
                mode: None
            })
            .unwrap_err(),
            "sandbox-policy: workspace root must be an absolute execution-world path"
        );
    }

    #[test]
    fn the_policy_context_renders_all_three_segments_verbatim() {
        let policy = SandboxExecutionPolicy {
            mode: SandboxMode::ReadOnly,
            workspace_root: "/ws".to_owned(),
            session_id: None,
            additional_writable_roots: None,
        };
        assert_eq!(
            render_policy_context(&policy),
            "Current FR file policy: read-only. Any available operation enforced by the FR \
file sandbox cannot modify files in the standing mode. Do not refuse a required modification \
from this policy alone: try an available tool normally and follow any denial and escalation \
guidance it returns."
        );
        let policy = SandboxExecutionPolicy {
            mode: SandboxMode::WorkspaceWrite,
            workspace_root: "/ws \"quoted\"".to_owned(),
            session_id: None,
            additional_writable_roots: None,
        };
        assert_eq!(
            render_policy_context(&policy),
            "Current FR file policy: workspace-write. Any available operation enforced by the \
FR file sandbox may modify files under the session workspace: \"/ws \\\"quoted\\\"\". Some \
platform temporary areas may also be writable."
        );
        let policy = SandboxExecutionPolicy {
            mode: SandboxMode::DangerFullAccess,
            workspace_root: "/ws".to_owned(),
            session_id: None,
            additional_writable_roots: None,
        };
        assert_eq!(
            render_policy_context(&policy),
            "Current FR file policy: danger-full-access. The FR file sandbox does not restrict \
file modifications by available operations."
        );
    }

    #[test]
    fn the_fold_keeps_the_last_override_and_fails_closed_on_bad_words() {
        assert_eq!(fold_sandbox_mode(&[]).expect("empty"), None);
        let events = vec![
            json!({ "type": "session/start", "data": {} }),
            json!({ "type": SANDBOX_MODE_EVENT, "data": { "mode": "workspace-write" } }),
            json!({ "type": "approval/policy", "data": { "policy": "ask" } }),
            json!({ "type": SANDBOX_MODE_EVENT, "data": { "mode": "read-only", "source": "delegation" } }),
        ];
        assert_eq!(
            fold_sandbox_mode(&events).expect("fold"),
            Some(SandboxMode::ReadOnly)
        );
        let bad = vec![json!({ "type": SANDBOX_MODE_EVENT, "data": { "mode": "root" } })];
        assert_eq!(
            fold_sandbox_mode(&bad).unwrap_err(),
            "sandbox: sandbox/mode event carries an invalid mode word \"root\""
        );
        let bare = vec![json!({ "type": SANDBOX_MODE_EVENT, "data": {} })];
        assert_eq!(
            fold_sandbox_mode(&bare).unwrap_err(),
            "sandbox: sandbox/mode event carries no mode word"
        );
    }

    #[test]
    fn the_switch_event_data_is_the_mode_word() {
        assert_eq!(
            sandbox_mode_event_data(SandboxMode::WorkspaceWrite),
            json!({ "mode": "workspace-write" })
        );
    }
    #[test]
    fn writable_root_registrations_layer_over_configured_roots() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let shared_dir = std::env::temp_dir().join(format!("fr-sandbox-shared-{stamp}"));
        let extra_dir = std::env::temp_dir().join(format!("fr-sandbox-registered-{stamp}"));
        std::fs::create_dir_all(&shared_dir).expect("shared");
        std::fs::create_dir_all(&extra_dir).expect("extra");
        let shared = std::fs::canonicalize(&shared_dir)
            .expect("shared canonical")
            .to_string_lossy()
            .into_owned();
        let extra = std::fs::canonicalize(&extra_dir)
            .expect("extra canonical")
            .to_string_lossy()
            .into_owned();
        let home = PolicyHome::new(&PolicyConfig {
            mode: SandboxMode::WorkspaceWrite,
            workspace_root: Some("/ws".to_owned()),
            additional_writable_roots: Some(vec![shared.clone()]),
        })
        .expect("home");
        let request = ResolveRequest {
            session: Some((
                "s1".to_owned(),
                SessionFacts {
                    cwd: Some("/ws".to_owned()),
                    override_mode: None,
                },
            )),
            mode: None,
        };
        let before = home.resolve(&request).expect("before");
        assert_eq!(before.additional_writable_roots, Some(vec![shared.clone()]));
        let token = home
            .register_writable_root("s1", &extra)
            .expect("registers");
        let granted = home.resolve(&request).expect("granted");
        assert_eq!(
            granted.additional_writable_roots,
            Some(vec![shared.clone(), extra])
        );
        let other = home
            .resolve(&ResolveRequest {
                session: Some((
                    "s2".to_owned(),
                    SessionFacts {
                        cwd: Some("/ws".to_owned()),
                        override_mode: None,
                    },
                )),
                mode: None,
            })
            .expect("other session");
        assert_eq!(other.additional_writable_roots, Some(vec![shared.clone()]));
        assert!(home.unregister_writable_root(token));
        assert!(!home.unregister_writable_root(token));
        assert_eq!(
            home.resolve(&request)
                .expect("after")
                .additional_writable_roots,
            Some(vec![shared])
        );
        assert!(
            home.register_writable_root("s1", "relative").is_err(),
            "relative grants refuse"
        );
        let _ = std::fs::remove_dir_all(&shared_dir);
        let _ = std::fs::remove_dir_all(&extra_dir);
    }

    #[test]
    fn workspace_writable_roots_validate_additional_directories() {
        let dir = std::env::temp_dir().join(format!(
            "fr-sandbox-extra-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_nanos())
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let canonical = std::fs::canonicalize(&dir).expect("canonical");
        let roots = crate::roots::workspace_writable_roots(
            SandboxMode::WorkspaceWrite,
            "/ws",
            &[canonical.to_string_lossy().into_owned()],
        )
        .expect("roots");
        assert!(roots.contains(&canonical.to_string_lossy().into_owned()));
        crate::roots::workspace_writable_roots(
            SandboxMode::WorkspaceWrite,
            "/ws",
            &["/definitely/missing/fr-extra".to_owned()],
        )
        .unwrap_err();
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn resolve_refuses_an_invalid_additional_writable_root() {
        let home = PolicyHome::new(&PolicyConfig {
            mode: SandboxMode::WorkspaceWrite,
            workspace_root: Some("/ws".to_owned()),
            additional_writable_roots: Some(vec!["/definitely/missing/fr-extra".to_owned()]),
        })
        .expect("home");
        let error = home
            .resolve(&ResolveRequest::default())
            .expect_err("missing extra root");
        assert!(
            error.contains("Invalid additional writable directory"),
            "{error}"
        );
    }

    #[test]
    fn configured_additional_writable_roots_are_shared_by_every_session() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let shared_dir = std::env::temp_dir().join(format!("fr-sandbox-config-shared-{stamp}"));
        std::fs::create_dir_all(&shared_dir).expect("shared");
        let shared = std::fs::canonicalize(&shared_dir)
            .expect("shared canonical")
            .to_string_lossy()
            .into_owned();
        let home = PolicyHome::new(&PolicyConfig {
            mode: SandboxMode::WorkspaceWrite,
            workspace_root: Some("/ws".to_owned()),
            additional_writable_roots: Some(vec![shared.clone()]),
        })
        .expect("home");
        let resolve = |session: &str| {
            home.resolve(&ResolveRequest {
                session: Some((
                    session.to_owned(),
                    SessionFacts {
                        cwd: Some("/ws".to_owned()),
                        override_mode: None,
                    },
                )),
                mode: None,
            })
            .expect("resolve")
        };
        let first = resolve("parent");
        let second = resolve("child");
        assert_eq!(first.additional_writable_roots, Some(vec![shared.clone()]));
        assert_eq!(second.additional_writable_roots, Some(vec![shared]));
        let _ = std::fs::remove_dir_all(&shared_dir);
    }
}
