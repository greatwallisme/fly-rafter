//! User-facing permission presets over the independent sandbox-mode and
//! approval-policy knobs (dsh `@deepseek-ai/dsh-permission-presets`
//! parity, Q104′A: an independent plugin crate).
//!
//! A switch records the selected preset, then writes each changed knob
//! through its canonical write path: `sandbox/mode` and `approval/policy`
//! appends for the free-function setters (the `set` path and constructor
//! seeding), the `approval` service's notice-carrying `set-policy` for
//! the `/permission` command path. The read side exposes the process
//! catalog plus the current-value-only `permissions` projection.
//!
//! Folding ownership (Q110′A′): this crate self-holds the fold. Its own
//! reads pull the log over the `session-persistence` read face and fold
//! locally with [`fold_permissions`] — the same single implementation
//! its wire fold endpoint serves, so the self-read and the relayed
//! third-party read can never disagree.
//!
//! Structurally absent versus dsh (documented, not behavior deltas): the
//! Auto registration hook and catalog-changed emit (Q98-B ruling — the
//! derive auto-match arm is unreachable without it, and a stored `auto`
//! identity still refuses at pin); the optional settings and commands
//! children (no host service composes them in M1); the startup
//! `sessions.list()` seeding loop (Q106-A — no list face); the volatile
//! default-preset re-read (dylib config is baked immutable, so the
//! constructor's resolution stands).
//!
//! The sandbox-mode and approval-policy word lists are local mirrors of
//! the owner packages' exports: a value import across plugin crates would
//! collide on each artifact's `DOUGONG_PLUGIN_EXPORTS` symbol at link
//! time (the batch 2a fr-wire placement judgment), so each consumer
//! carries its own copy with this cross-reference.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use serde_json::Value;

pub mod plugin_shell;
pub mod service;

/// Every sandbox mode (dsh `SANDBOX_MODES`).
pub const SANDBOX_MODES: [&str; 3] = ["read-only", "workspace-write", "danger-full-access"];

/// Every approval policy word (dsh `APPROVAL_POLICIES`).
pub const APPROVAL_POLICIES: [&str; 2] = ["ask", "never"];

/// Returned when effective knob values match no available preset; never
/// a switch target or event payload.
pub const CUSTOM_PRESET: &str = "custom";

/// Canonical identity of the experimental per-call review preset (the
/// Auto integration's fixed name; the hook itself is Q98-B-absent).
pub const AUTO_PRESET: &str = "auto";

/// The `permissions` projection's registered key.
pub const PROJECTION_KEY: &str = "permissions";

/// The `permissions` projection's state version (dsh `stateVersion: 2`).
pub const PROJECTION_STATE_VERSION: u64 = 2;

/// One file-effect sandbox mode (dsh `SandboxMode`, local mirror).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SandboxMode {
    /// `read-only`.
    ReadOnly,
    /// `workspace-write`.
    WorkspaceWrite,
    /// `danger-full-access`.
    DangerFullAccess,
}

impl SandboxMode {
    /// The wire word.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::WorkspaceWrite => "workspace-write",
            Self::DangerFullAccess => "danger-full-access",
        }
    }

    /// Parses one wire word (`None` on any other spelling).
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "read-only" => Some(Self::ReadOnly),
            "workspace-write" => Some(Self::WorkspaceWrite),
            "danger-full-access" => Some(Self::DangerFullAccess),
            _ => None,
        }
    }
}

/// One approval policy word (dsh `ApprovalPolicy`, local mirror).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ApprovalPolicy {
    /// `ask`.
    Ask,
    /// `never`.
    Never,
}

impl ApprovalPolicy {
    /// The wire word.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Never => "never",
        }
    }

    /// Parses one wire word (`None` on any other spelling).
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "ask" => Some(Self::Ask),
            "never" => Some(Self::Never),
            _ => None,
        }
    }
}

/// One preset's sandbox/approval bundle and optional client presentation.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetSpec {
    /// The `sandbox/mode` value the preset writes through.
    pub sandbox: SandboxMode,
    /// The `approval/policy` value the preset writes through.
    pub approval: ApprovalPolicy,
    /// The display label a client shows; the raw table key when omitted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// One user-facing sentence; omitted when not configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// The projection unit's knob state: the last seen value of each knob
/// event, `None` before an override (composition defaults apply at view
/// time).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct KnobState {
    /// Last `permission/preset` payload.
    pub preset: Option<String>,
    /// Last `sandbox/mode` payload.
    pub sandbox: Option<SandboxMode>,
    /// Last `approval/policy` payload.
    pub approval: Option<ApprovalPolicy>,
}

/// Projection state for permission overrides and constructor-seed status
/// (the wire shape is the dsh flat object: the knob fields inline, then
/// `seeded`).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PermissionProjectionState {
    /// The knob state.
    #[serde(flatten)]
    pub knobs: KnobState,
    /// Whether the log contains a constructor-seed boundary.
    pub seeded: bool,
}

/// One-event permission-state transition (the projection unit's `apply`):
/// unrelated events leave the state untouched.
///
/// # Errors
///
/// dsh's typed apply cannot fail; over the wire an event whose knob data
/// is not a vocabulary word fails closed rather than folding garbage.
pub fn apply_permission_event(
    state: &mut PermissionProjectionState,
    event: &Value,
) -> Result<(), String> {
    let type_name = event.get("type").and_then(Value::as_str).unwrap_or("");
    let data = event.get("data").cloned().unwrap_or(Value::Null);
    match type_name {
        "permission/preset" => {
            state.knobs.preset = data
                .get("preset")
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
        "sandbox/mode" => {
            let word = data.get("mode").and_then(Value::as_str).unwrap_or("");
            state.knobs.sandbox = Some(SandboxMode::parse(word).ok_or_else(|| {
                format!("permission: sandbox/mode event carries an invalid mode word \"{word}\"")
            })?);
        }
        "approval/policy" => {
            let word = data.get("policy").and_then(Value::as_str).unwrap_or("");
            state.knobs.approval = Some(ApprovalPolicy::parse(word).ok_or_else(|| {
                format!(
                    "permission: approval/policy event carries an invalid policy word \"{word}\""
                )
            })?);
        }
        "session/end-seed" => {
            state.seeded = true;
        }
        _ => {}
    }
    Ok(())
}

/// Folds a full session log into the `permissions` projection state (the
/// single implementation behind both the self-read and the wire fold
/// endpoint; dsh `init` starts every knob at its composition default).
///
/// # Errors
///
/// Propagates the first knob-data refusal (see
/// [`apply_permission_event`]).
pub fn fold_permissions(events: &[Value]) -> Result<PermissionProjectionState, String> {
    fold_permissions_from(None, None, events)
}

/// Folds a stored checkpoint seed plus the events after its watermark.
///
/// The seeded-tail face (REQ-FR-SESSION-23): an absent or malformed seed
/// falls back to the full-log fold; an absent `from_seq` folds every
/// supplied event.
///
/// # Errors
///
/// Propagates the first knob-data refusal.
pub fn fold_permissions_from(
    seed: Option<&Value>,
    from_seq: Option<i64>,
    events: &[Value],
) -> Result<PermissionProjectionState, String> {
    let mut state = seed
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default();
    for event in events {
        if from_seq.is_some_and(|from| {
            event
                .get("seq")
                .and_then(Value::as_i64)
                .is_some_and(|seq| seq <= from)
        }) {
            continue;
        }
        apply_permission_event(&mut state, event)?;
    }
    Ok(state)
}

/// The session-log seam: append one typed event, read one session's event
/// window (the same shape the approval shell carries).
pub trait SessionLog: Send + Sync {
    /// Appends one typed event.
    ///
    /// # Errors
    ///
    /// Returns the append refusal text.
    fn append(&self, session: &str, type_name: &str, data: Value) -> Result<(), String>;

    /// Reads one session's stored events from index `from` onward.
    ///
    /// `from` indexes the stored event list, so a caller that already
    /// folded a prefix asks only for the tail (the `working-directory`
    /// `read_from` twin: the owner's watermark keeps the read cost at the
    /// tail instead of the whole log).
    ///
    /// # Errors
    ///
    /// Returns the read refusal text (including a `from` past the log's
    /// end).
    fn read_from(&self, session: &str, from: u64) -> Result<ColdLog, String>;
}

/// One cold read of a session's stored event window.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ColdLog {
    /// The stored events from the requested index onward, in log order.
    pub events: Vec<Value>,
    /// The log's total stored event count when the source reports one.
    /// `None` means the source sent only the window it was asked for, so
    /// the watermark advances by the window length instead.
    pub total: Option<u64>,
    /// The session header the reply carried (an absent header on a
    /// source that does not report one). The fold watermark belongs to
    /// one log incarnation, so a header naming a different incarnation
    /// (`identity_of`) resets the sideways entry.
    pub header: Value,
}

/// The live sandbox-mode read seam (dsh `ctx.shell.sandboxMode`; the
/// `'sandbox-policy'` service face over the wire).
pub trait SandboxModeRead: Send + Sync {
    /// Reads the deployment's default sandbox mode.
    ///
    /// # Errors
    ///
    /// Returns the seam refusal text (service absent or failed).
    fn sandbox_mode(&self) -> Result<SandboxMode, String>;
}

/// The notice-carrying approval write seam (dsh `ctx.approval.setPolicy`;
/// the command path only — the free-function path appends directly).
pub trait ApprovalSetPolicy: Send + Sync {
    /// Switches the session's policy with the user notice.
    ///
    /// # Errors
    ///
    /// Returns the set-policy refusal text.
    fn set_policy(&self, agent: &str, policy: ApprovalPolicy) -> Result<(), String>;
}

/// One command settlement (dsh `/permission` handler return).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutcome {
    /// `success` or `error`.
    pub kind: &'static str,
    /// The settlement text.
    pub text: String,
}

impl CommandOutcome {
    /// A success settlement.
    #[must_use]
    pub const fn success(text: String) -> Self {
        Self {
            kind: "success",
            text,
        }
    }

    /// An error settlement.
    #[must_use]
    pub const fn error(text: String) -> Self {
        Self {
            kind: "error",
            text,
        }
    }
}

/// Presentation for one available preset or the derived `custom` value.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PresetOption {
    /// Stable option value.
    pub value: String,
    /// The display label.
    pub name: String,
    /// One user-facing sentence; omitted when not configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Process-level permission catalog.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PermissionCatalog {
    /// Every currently selectable preset, in contribution order.
    pub options: Vec<PresetOption>,
    /// Configured presets eligible as defaults for future sessions.
    pub default_options: Vec<PresetOption>,
    /// The effective default for new sessions.
    pub default_preset: String,
}

/// One session's folded permission state plus its watermark (the number
/// of stored events already folded in). The entry is created on first use
/// and dropped at the `session/disposed` edge, so the table is bounded by
/// the live session count.
#[derive(Debug, Clone, Default)]
struct SessionSlot {
    /// The folded state; `None` until the first read.
    state: Option<PermissionProjectionState>,
    /// How many stored events `state` already accounts for.
    folded: u64,
    /// The identity of the log incarnation whose events `folded` counts
    /// (the header id plus its creation instant). A session re-created
    /// under the same id starts a different log, and continuing from the
    /// old watermark would fold its unrelated tail onto the previous
    /// incarnation's state.
    incarnation: Option<(String, i64)>,
}

/// The fold-identity of one stored log: the header's id and creation
/// instant (`None` when the source reports no usable header, which leaves
/// the entry trusting its watermark exactly as before).
///
/// Both fields are required (the `working-directory` `incarnation_of`
/// twin): a header that omits the creation instant cannot distinguish two
/// incarnations, so it must not claim one — a defaulted instant would make
/// every later header that does report one look like a re-creation.
fn identity_of(header: &Value) -> Option<(String, i64)> {
    let id = header.get("id").and_then(Value::as_str)?.to_owned();
    let created = header.get("createdAt").and_then(Value::as_i64)?;
    Some((id, created))
}

/// Owns the deployment's configured permission presets and their write
/// path. Requires a confining sandbox policy seam and the approval
/// default; unmatched knob values report [`CUSTOM_PRESET`], never an
/// error.
///
/// The self-read keeps one private `SessionSlot` per live session: the first
/// read folds the whole log, later reads ask only for the tail past the
/// watermark (the `working-directory` judgment — the relay's `stateOf`
/// would re-enter this activation's own fold endpoint and fail with
/// `STATUS_REENTRANCY`, so the owner keeps the watermark itself).
#[derive(Debug, Clone)]
pub struct PermissionPresets {
    presets: Vec<(String, PresetSpec)>,
    default_preset: Option<String>,
    approval_default: ApprovalPolicy,
    /// One entry per live session, behind an `Arc` so a clone shares the
    /// fold watermark the original accumulated. The table lock is held only
    /// to look the entry up. The per-session lock IS held across the log
    /// read: that is what serializes two concurrent folds of one session
    /// (the `working-directory` `SessionSlot` shape), and it cannot
    /// re-enter — the fold endpoint this crate serves takes no slot lock.
    sessions: Arc<Mutex<HashMap<String, Arc<Mutex<SessionSlot>>>>>,
    /// Per-session mutation serial: initial-permission pinning, the read of
    /// the current preset, `set` and the write leg of the `/permission`
    /// command all hold this lock across their read-fold-append sequence.
    /// The `session/created` pin runs off-lane in the plugin shell, so
    /// without this serial a webhook/consumer switch racing session creation
    /// could interleave its appends and let the pin overwrite the requested
    /// preset. Entries are reclaimed by the last operation that releases them,
    /// so the table stays bounded by in-flight operations rather than every
    /// session ever seen.
    operations: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
}

/// Reclaims one per-session operation serial after its operation drops the
/// lock, unless another operation still holds or awaits the same serial.
struct OperationReclaim<'a> {
    operations: &'a Mutex<HashMap<String, Arc<Mutex<()>>>>,
    session: &'a str,
    operation: Weak<Mutex<()>>,
}

impl Drop for OperationReclaim<'_> {
    fn drop(&mut self) {
        let mut operations = self
            .operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(current) = operations.get(self.session) else {
            return;
        };
        // The table and the caller's local `Arc` are the only holders when no
        // other operation holds or awaits this serial.
        if self.operation.strong_count() == 2
            && Weak::ptr_eq(&self.operation, &Arc::downgrade(current))
        {
            operations.remove(self.session);
        }
    }
}

impl PermissionPresets {
    /// Validates and assembles the service: the reserved-name refusals,
    /// the confining-executor requirement, and the composed-default
    /// checks, in the dsh constructor's order.
    ///
    /// # Errors
    ///
    /// Returns the dsh constructor refusal texts verbatim.
    pub fn try_new(
        presets: Vec<(String, PresetSpec)>,
        default_preset: Option<String>,
        mode: Option<&SandboxMode>,
        approval_default: ApprovalPolicy,
    ) -> Result<Self, String> {
        if presets.iter().any(|(name, _)| name == CUSTOM_PRESET) {
            return Err(format!(
                "permission: \"{CUSTOM_PRESET}\" is reserved for the derived not-a-preset state and cannot name a table entry"
            ));
        }
        if presets.iter().any(|(name, _)| name == AUTO_PRESET) {
            return Err(format!(
                "permission: \"{AUTO_PRESET}\" is reserved and cannot name a configured preset"
            ));
        }
        let Some(mode) = mode else {
            return Err(
                "permission: the mounted bash executor does not confine (no sandboxMode) \
— presets bundle a sandbox mode, so composing this plugin over an unconfined executor \
is a misconfiguration"
                    .to_owned(),
            );
        };
        let empty = KnobState::default();
        let inferred = derive_of(&presets, &empty, *mode, approval_default);
        let default_preset = default_preset.unwrap_or(inferred);
        if default_preset == CUSTOM_PRESET {
            return Err(
                "permission: composed sandbox and approval defaults match no preset; \
configure defaultPreset explicitly"
                    .to_owned(),
            );
        }
        resolve_of(&presets, &default_preset)?;
        Ok(Self {
            presets,
            default_preset: Some(default_preset),
            approval_default,
            sessions: Arc::new(Mutex::new(HashMap::new())),
            operations: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    /// The advertised preset names: configured entries in declaration
    /// order (Auto joins only while its integration is live — Q98-B
    /// leaves that hook absent, so it never joins here).
    #[must_use]
    pub fn names(&self) -> Vec<&str> {
        self.presets.iter().map(|(name, _)| name.as_str()).collect()
    }

    /// The preset currently selected as the default for future sessions.
    #[must_use]
    pub fn default_preset(&self) -> &str {
        // The baked config is immutable, so the constructor's resolution
        // stands (dsh re-reads a volatile here).
        self.default_preset.as_deref().unwrap_or(CUSTOM_PRESET)
    }

    /// Resolves the preset matching the effective knob values: a
    /// still-matching last selection wins shared-bundle ties, otherwise
    /// the first configured match wins, otherwise [`CUSTOM_PRESET`].
    #[must_use]
    pub fn derive(&self, state: &KnobState, mode: &SandboxMode) -> String {
        derive_of(&self.presets, state, *mode, self.approval_default)
    }

    /// Resolves an available preset's knob bundle.
    ///
    /// # Errors
    ///
    /// Returns the dsh `resolve` refusal verbatim.
    pub fn resolve(&self, name: &str) -> Result<&PresetSpec, String> {
        resolve_of(&self.presets, name)
    }

    /// Builds the client option for an available preset or
    /// [`CUSTOM_PRESET`]; a missing label falls back to the preset key.
    ///
    /// # Errors
    ///
    /// Returns the dsh `resolve` refusal verbatim.
    pub fn option_of(&self, name: &str) -> Result<PresetOption, String> {
        if name == CUSTOM_PRESET {
            return Ok(PresetOption {
                value: CUSTOM_PRESET.to_owned(),
                name: "Custom".to_owned(),
                description: Some(
                    "Current sandbox and approval settings do not match a preset.".to_owned(),
                ),
            });
        }
        let spec = self.resolve(name)?;
        Ok(PresetOption {
            value: name.to_owned(),
            name: spec.name.clone().unwrap_or_else(|| name.to_owned()),
            description: spec.description.clone(),
        })
    }

    /// Reads the complete process-level catalog.
    ///
    /// # Errors
    ///
    /// Returns the live mode-read refusal.
    pub fn catalog(&self, mode_read: &dyn SandboxModeRead) -> Result<PermissionCatalog, String> {
        // dsh `catalog()` reports `defaultSettings().defaultPreset`: the
        // configured `defaultPreset` when present, the derived preset
        // otherwise. The mode read stays because an unconfined executor
        // must still refuse the catalog call.
        let _ = mode_read.sandbox_mode()?;
        let default_preset = self.default_preset().to_owned();
        let options = self
            .names()
            .into_iter()
            .map(|name| self.option_of(name))
            .collect::<Result<Vec<_>, _>>()?;
        let default_options = self
            .presets
            .iter()
            .map(|(name, _)| self.option_of(name))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(PermissionCatalog {
            options,
            default_options,
            default_preset,
        })
    }

    /// The per-session mutation serial (held across one read-fold-append
    /// sequence).
    fn operation_lock(&self, session: &str) -> Arc<Mutex<()>> {
        let mut operations = self
            .operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Arc::clone(
            operations
                .entry(session.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    /// Runs one per-session operation under its mutation serial and reclaims
    /// the serial entry once no other operation holds or awaits it.
    fn with_operation<T>(
        &self,
        session: &str,
        run: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let operation = self.operation_lock(session);
        let _reclaim = OperationReclaim {
            operations: &self.operations,
            session,
            operation: Arc::downgrade(&operation),
        };
        let _guard = operation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        run()
    }

    /// The preset currently effective for one session: fold its log, then
    /// derive (Q110′A′ self-read).
    ///
    /// # Errors
    ///
    /// Returns the read or fold refusal.
    pub fn current(
        &self,
        session: &str,
        log: &dyn SessionLog,
        mode_read: &dyn SandboxModeRead,
    ) -> Result<String, String> {
        self.with_operation(session, || {
            let state = self.projection_state(session, log)?;
            let mode = mode_read.sandbox_mode()?;
            Ok(self.derive(&state.knobs, &mode))
        })
    }

    /// Records a changed preset, then updates each changed knob through
    /// the free-function write path (dsh `set`).
    ///
    /// # Errors
    ///
    /// Returns the read, fold, or append refusal.
    pub fn set(
        &self,
        session: &str,
        name: &str,
        log: &dyn SessionLog,
        mode_read: &dyn SandboxModeRead,
    ) -> Result<(), String> {
        let writer = DirectApproval { log };
        self.with_operation(session, || {
            self.apply(session, name, log, mode_read, &writer)
        })
    }

    /// The `/permission` command's behavior face (the one write path a
    /// client uses): empty input reports the current preset, an unknown
    /// name settles as an error, and a known name applies through the
    /// notice-carrying approval write path.
    ///
    /// # Errors
    ///
    /// Returns the read, fold, or write refusal (a settlement is not an
    /// error).
    pub fn command_permission(
        &self,
        agent_session: &str,
        raw_input: &str,
        log: &dyn SessionLog,
        mode_read: &dyn SandboxModeRead,
        approval: &dyn ApprovalSetPolicy,
    ) -> Result<CommandOutcome, String> {
        let name = raw_input.trim();
        let available = self.names().join(", ");
        if name.is_empty() {
            let current = self.current(agent_session, log, mode_read)?;
            return Ok(CommandOutcome::success(format!(
                "current preset {current} (available: {available})"
            )));
        }
        if !self.names().contains(&name) {
            return Ok(CommandOutcome::error(format!(
                "unknown preset \"{name}\" (available: {available})"
            )));
        }
        self.with_operation(agent_session, || {
            self.apply(agent_session, name, log, mode_read, approval)
        })?;
        Ok(CommandOutcome::success(format!("preset {name}")))
    }

    /// Fills every missing permission fact before a session is published
    /// (the `session/created` seeding hook): a genuinely fresh session
    /// uses the current default; seeded or partially initialized sessions
    /// preserve their effective knob values and only gain the missing
    /// durable facts; a stored Auto identity refuses without its live
    /// integration.
    ///
    /// # Errors
    ///
    /// Returns the dsh pin refusals verbatim, or the read/append
    /// refusal.
    pub fn pin_initial_permission(
        &self,
        session: &str,
        log: &dyn SessionLog,
        mode_read: &dyn SandboxModeRead,
    ) -> Result<(), String> {
        self.with_operation(session, || {
            let state = self.projection_state(session, log)?;
            if state.knobs.preset.as_deref() == Some(AUTO_PRESET) {
                // The admission call that would follow needs the Q98-B-absent
                // Auto hook, so a stored Auto identity always refuses here.
                return Err(
                    "permission: cannot restore preset \"auto\" without its active integration"
                        .to_owned(),
                );
            }
            if state.knobs.preset.is_none()
                && state.knobs.sandbox.is_none()
                && state.knobs.approval.is_none()
                && !state.seeded
            {
                let name = self.default_preset().to_owned();
                let spec = self.resolve(&name)?.clone();
                log.append(
                    session,
                    "permission/preset",
                    serde_json::json!({ "preset": name }),
                )?;
                log.append(
                    session,
                    "sandbox/mode",
                    serde_json::json!({ "mode": spec.sandbox.as_str() }),
                )?;
                log.append(
                    session,
                    "approval/policy",
                    serde_json::json!({ "policy": spec.approval.as_str() }),
                )?;
                return Ok(());
            }
            let mode = mode_read.sandbox_mode()?;
            let effective = self.derive(&state.knobs, &mode);
            if state.knobs.preset.is_none() && effective != CUSTOM_PRESET {
                log.append(
                    session,
                    "permission/preset",
                    serde_json::json!({ "preset": effective }),
                )?;
            }
            if state.knobs.sandbox.is_none() {
                log.append(
                    session,
                    "sandbox/mode",
                    serde_json::json!({ "mode": mode.as_str() }),
                )?;
            }
            if state.knobs.approval.is_none() {
                log.append(
                    session,
                    "approval/policy",
                    serde_json::json!({ "policy": self.approval_default.as_str() }),
                )?;
            }
            Ok(())
        })
    }

    /// Apply one preset through its durable identity and canonical knob
    /// setters: the preset event first (only on a change), then each
    /// changed knob through its own write path.
    fn apply(
        &self,
        session: &str,
        name: &str,
        log: &dyn SessionLog,
        mode_read: &dyn SandboxModeRead,
        set_approval: &dyn ApprovalSetPolicy,
    ) -> Result<(), String> {
        let spec = self.resolve(name)?.clone();
        let knobs = self.projection_state(session, log)?.knobs;
        let mode = mode_read.sandbox_mode()?;
        let current = self.derive(&knobs, &mode);
        if current != name {
            log.append(
                session,
                "permission/preset",
                serde_json::json!({ "preset": name }),
            )?;
        }
        if spec.sandbox != knobs.sandbox.unwrap_or(mode) {
            log.append(
                session,
                "sandbox/mode",
                serde_json::json!({ "mode": spec.sandbox.as_str() }),
            )?;
        }
        if spec.approval != knobs.approval.unwrap_or(self.approval_default) {
            set_approval.set_policy(session, spec.approval)?;
        }
        Ok(())
    }

    /// Forgets one session's fold watermark (the `session/disposed`
    /// edge): the entry leaves with the session, so a long-lived process
    /// does not accumulate one per session ever seen.
    ///
    /// # Panics
    ///
    /// Panics when the session table lock is poisoned.
    pub fn forget_session(&self, session: &str) {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(session);
        let mut operations = self
            .operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if operations
            .get(session)
            .is_some_and(|operation| Arc::strong_count(operation) == 1)
        {
            operations.remove(session);
        }
    }

    /// The live entry for one session, created on first use.
    ///
    /// The returned `Arc` identifies the incarnation of the entry: a
    /// failure handler compares it against the table before reclaiming, so
    /// it can never drop an entry a concurrent fold already replaced.
    fn slot(&self, session: &str) -> Arc<Mutex<SessionSlot>> {
        Arc::clone(
            self.sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entry(session.to_owned())
                .or_default(),
        )
    }

    /// The number of live session entries (the table-bound pin).
    #[cfg(test)]
    pub(crate) fn session_count(&self) -> usize {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    /// The number of idle or in-flight operation serials (the operation-table
    /// bound).
    #[cfg(test)]
    pub(crate) fn operation_count(&self) -> usize {
        self.operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    /// Folds one session's log into the projection state (the Q110′A′
    /// self-read; the registration this crate files at setup makes the
    /// same fold reachable for third parties through the relay).
    ///
    /// The first read folds the whole log; later reads ask only for the
    /// events past this session's watermark. A shorter log than the
    /// watermark means the session was re-created under the same id, so
    /// the entry folds from the start again rather than trusting a stale
    /// watermark.
    fn projection_state(
        &self,
        session: &str,
        log: &dyn SessionLog,
    ) -> Result<PermissionProjectionState, String> {
        let slot = self.slot(session);
        let mut entry = slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let window = match Self::read_window(session, &mut entry, log) {
            Ok(window) => window,
            Err(error) => return Err(self.abandon_cold_entry(session, &slot, entry, error)),
        };
        let seed = entry
            .state
            .as_ref()
            .and_then(|state| serde_json::to_value(state).ok());
        let state = match fold_permissions_from(seed.as_ref(), None, &window.events) {
            Ok(state) => state,
            Err(error) => return Err(self.abandon_cold_entry(session, &slot, entry, error)),
        };
        entry.folded = window.total.unwrap_or_else(|| {
            entry
                .folded
                .saturating_add(u64::try_from(window.events.len()).unwrap_or_default())
        });
        entry.state = Some(state.clone());
        drop(entry);
        Ok(state)
    }

    /// Reclaims the entry of a fold that never landed and returns the error
    /// to propagate.
    ///
    /// A cold entry exists only to hold a fold that succeeded, so a failed
    /// cold fold must not leave one behind: the pin lane can run after the
    /// `session/disposed` edge already forgot the session (a create/dispose
    /// race), and its failing read would otherwise re-create an entry that
    /// nothing ever forgets — the table would grow by one per such race
    /// instead of staying bounded by the live sessions.
    ///
    /// The reclaim is identity-checked: this call's `slot` must still be
    /// the table's current entry, so a concurrent fold that replaced it is
    /// never evicted. The in-flight generation is kept in a token that is
    /// only computed on the failure path (the success path never locks the
    /// table again).
    fn abandon_cold_entry(
        &self,
        session: &str,
        slot: &Arc<Mutex<SessionSlot>>,
        entry: MutexGuard<'_, SessionSlot>,
        error: String,
    ) -> String {
        let cold = entry.state.is_none() && entry.folded == 0;
        drop(entry);
        if cold {
            let mut table = self
                .sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if table
                .get(session)
                .is_some_and(|current| Arc::ptr_eq(current, slot))
            {
                table.remove(session);
            }
        }
        error
    }

    /// Reads the window a fold must apply: the tail past the watermark on
    /// a warm entry, the whole log on a cold one, and a fresh read from the
    /// start when the reply reveals a different log incarnation (a shrunk
    /// log or a new header identity).
    fn read_window(
        session: &str,
        slot: &mut SessionSlot,
        log: &dyn SessionLog,
    ) -> Result<ColdLog, String> {
        // A watermark only counts once a state was folded against it; an
        // entry that never folded has nothing to trust yet.
        let from = if slot.state.is_some() { slot.folded } else { 0 };
        let window = match log.read_from(session, from) {
            Ok(window) => window,
            // A tail read past the end means the log shrank (a re-created
            // id): fold from the start and let a genuine refusal surface.
            Err(_error) if from > 0 => {
                Self::reset(slot);
                log.read_from(session, 0)?
            }
            Err(error) => return Err(error),
        };
        // A header naming another incarnation resets the entry even when
        // its log is no shorter than the one the watermark counted: the
        // window just read overlaps the old incarnation only past the
        // watermark, so restart from the start. The entry then adopts the
        // new identity, so the NEXT read asks for a tail again instead of
        // re-reading the whole log forever.
        let identity = identity_of(&window.header);
        if slot.incarnation.is_some() && identity != slot.incarnation {
            Self::reset(slot);
            let fresh = log.read_from(session, 0)?;
            // Adopt the new incarnation on the reset path too: without this
            // the entry stays anchored to the log that went away and every
            // later read re-detects a re-creation (a whole-log read each
            // time — the cost this cache exists to remove).
            slot.incarnation = identity;
            return Ok(fresh);
        }
        if slot.incarnation.is_none() {
            slot.incarnation = identity;
        }
        Ok(window)
    }

    /// Forgets everything the entry derived from one log (the
    /// `working-directory` `reset` twin, incarnation included: the identity
    /// belonged to the log that went away).
    fn reset(slot: &mut SessionSlot) {
        slot.state = None;
        slot.folded = 0;
        slot.incarnation = None;
    }
}

/// The free-function approval write path (dsh `setApprovalPolicy`): one
/// plain `approval/policy` append, no notice.
struct DirectApproval<'a> {
    log: &'a dyn SessionLog,
}

impl ApprovalSetPolicy for DirectApproval<'_> {
    fn set_policy(&self, agent: &str, policy: ApprovalPolicy) -> Result<(), String> {
        self.log.append(
            agent,
            "approval/policy",
            serde_json::json!({ "policy": policy.as_str() }),
        )
    }
}

/// The shared mathematics of `current` and the projection unit's view.
fn derive_of(
    presets: &[(String, PresetSpec)],
    state: &KnobState,
    mode: SandboxMode,
    approval_default: ApprovalPolicy,
) -> String {
    let sandbox = state.sandbox.unwrap_or(mode);
    let approval = state.approval.unwrap_or(approval_default);
    // A still-matching selection returns its own name. dsh's
    // still-selected-Auto arm (matching `never` with the stored Auto's
    // sandbox) needs the live Auto integration; without the Q98-B-absent
    // hook `auto` never resolves to a spec, so that arm cannot fire and
    // stays documented rather than dead-coded.
    if let Some(preset) = &state.preset
        && let Some((_, spec)) = presets.iter().find(|(name, _)| name == preset)
        && spec.sandbox == sandbox
        && spec.approval == approval
    {
        return preset.clone();
    }
    for (name, spec) in presets {
        if spec.sandbox == sandbox && spec.approval == approval {
            return name.clone();
        }
    }
    CUSTOM_PRESET.to_owned()
}

/// The spec resolver over one table.
fn resolve_of<'a>(
    presets: &'a [(String, PresetSpec)],
    name: &str,
) -> Result<&'a PresetSpec, String> {
    presets.iter().find(|(known, _)| known == name).map_or_else(
        || {
            let names = presets
                .iter()
                .map(|(known, _)| known.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            Err(format!(
                "permission: unknown preset \"{name}\" (known: {names})"
            ))
        },
        |(_, spec)| Ok(spec),
    )
}

/// The deployment's baked preset table — the exact three bare-key
/// entries the headless bundle pins (dsh base `cordis.patch.yml`).
#[must_use]
pub fn baked_presets() -> Vec<(String, PresetSpec)> {
    vec![
        (
            "read-only".to_owned(),
            PresetSpec {
                sandbox: SandboxMode::ReadOnly,
                approval: ApprovalPolicy::Ask,
                name: None,
                description: None,
            },
        ),
        (
            "workspace-write".to_owned(),
            PresetSpec {
                sandbox: SandboxMode::WorkspaceWrite,
                approval: ApprovalPolicy::Ask,
                name: None,
                description: None,
            },
        ),
        (
            "danger-full-access".to_owned(),
            PresetSpec {
                sandbox: SandboxMode::DangerFullAccess,
                approval: ApprovalPolicy::Never,
                name: None,
                description: None,
            },
        ),
    ]
}

/// The deployment's baked `defaultPreset` — the bundle pins no key, so
/// the composed default applies (the inferred preset).
#[must_use]
pub const fn baked_default_preset() -> Option<String> {
    None
}

/// The deployment's baked approval default — the exact expression the
/// headless bundle pins for the approval plugin's config row (the
/// baked-config judgment; fr-approval carries the same expression).
#[must_use]
pub fn baked_default_approval_policy() -> ApprovalPolicy {
    baked_default_approval_policy_from(
        fr_config::process::var("FR_PERMISSION_MODE")
            .ok()
            .as_deref(),
    )
}

/// The pure form of the baked approval default (the bundle expression:
/// unset or anything but `danger-full-access` means the interactive
/// default).
#[must_use]
pub fn baked_default_approval_policy_from(mode: Option<&str>) -> ApprovalPolicy {
    match mode {
        Some("danger-full-access") => ApprovalPolicy::Never,
        _ => ApprovalPolicy::Ask,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AUTO_PRESET, ApprovalPolicy, ApprovalSetPolicy, CUSTOM_PRESET, CommandOutcome,
        PermissionPresets, PresetSpec, SandboxMode, baked_default_approval_policy_from,
        baked_presets, fold_permissions, fold_permissions_from,
    };
    use serde_json::{Value, json};
    use std::sync::Mutex;

    fn table() -> Vec<(String, PresetSpec)> {
        baked_presets()
    }

    fn service() -> PermissionPresets {
        PermissionPresets::try_new(
            table(),
            None,
            Some(&SandboxMode::WorkspaceWrite),
            ApprovalPolicy::Ask,
        )
        .expect("assembles")
    }

    /// A recording log: appends land in one vector, reads replay a seed
    /// (windowed by the requested `from`) and record every window.
    struct FakeLog {
        appends: Mutex<Vec<(String, String, Value)>>,
        reads: Mutex<Vec<u64>>,
        seed: Mutex<Vec<Value>>,
        /// The header instant this fixture reports: every `FakeLog` is a
        /// distinct log incarnation (the production header's `createdAt`
        /// discriminator), so reusing one service across fixtures resets
        /// the watermark exactly as a re-created session does.
        created_at: i64,
        /// Whether every read refuses (the `gone()` fixture).
        gone: bool,
    }

    impl FakeLog {
        fn new(seed: Vec<Value>) -> Self {
            use std::sync::atomic::{AtomicI64, Ordering};
            static NEXT: AtomicI64 = AtomicI64::new(1);
            Self {
                appends: Mutex::new(Vec::new()),
                reads: Mutex::new(Vec::new()),
                seed: Mutex::new(seed),
                created_at: NEXT.fetch_add(1, Ordering::Relaxed),
                gone: false,
            }
        }

        fn recorded(&self) -> Vec<(String, String, Value)> {
            self.appends.lock().expect("lock").clone()
        }

        /// The `from` index of every read, in call order.
        fn reads(&self) -> Vec<u64> {
            self.reads.lock().expect("lock").clone()
        }

        /// Appends one event to the fixture's stored log.
        fn seed_push(&self, event: Value) {
            self.seed.lock().expect("seed lock").push(event);
        }

        /// A log that refuses every read (the session left the store).
        fn gone() -> Self {
            Self {
                seed: Mutex::new(Vec::new()),
                reads: Mutex::new(Vec::new()),
                appends: Mutex::new(Vec::new()),
                created_at: 0,
                gone: true,
            }
        }
    }

    impl super::SessionLog for FakeLog {
        fn append(&self, session: &str, type_name: &str, data: Value) -> Result<(), String> {
            self.appends.lock().expect("lock").push((
                session.to_owned(),
                type_name.to_owned(),
                data,
            ));
            Ok(())
        }

        fn read_from(&self, _session: &str, from: u64) -> Result<super::ColdLog, String> {
            self.reads.lock().expect("lock").push(from);
            if self.gone {
                return Err(format!("session is not live in this store (from {from})"));
            }
            let seed = self.seed.lock().expect("seed lock");
            let start = usize::try_from(from).unwrap_or(usize::MAX);
            if start > seed.len() {
                return Err(format!("from {from} is past the log end"));
            }
            let total = u64::try_from(seed.len()).ok();
            Ok(super::ColdLog {
                events: seed[start..].to_vec(),
                total,
                header: json!({ "id": "s1", "createdAt": self.created_at }),
            })
        }
    }

    fn event(type_name: &str, data: &Value) -> Value {
        json!({ "type": type_name, "data": data.clone() })
    }

    // The fold: four arms, overwrite semantics, unrelated passthrough.

    #[test]
    fn fold_from_seeds_and_skips_the_checkpoint_prefix() {
        let first = json!({
            "type": "permission/preset", "seq": 1, "data": {"preset": "read-only"},
        });
        let second = json!({
            "type": "permission/preset", "seq": 2, "data": {"preset": "danger-full-access"},
        });
        let seed_state = fold_permissions(std::slice::from_ref(&first)).expect("seed");
        let seed = serde_json::to_value(&seed_state).expect("seed encodes");
        let state = fold_permissions_from(Some(&seed), Some(1), &[first.clone(), second.clone()])
            .expect("seeded tail");
        assert_eq!(state.knobs.preset.as_deref(), Some("danger-full-access"));
        let tail = fold_permissions_from(None, Some(1), &[first.clone(), second])
            .expect("tail from default");
        assert_eq!(tail.knobs.preset.as_deref(), Some("danger-full-access"));
        let empty = fold_permissions_from(None, Some(1), &[first]).expect("empty tail");
        assert_eq!(empty.knobs.preset, None, "the prefix is skipped");
    }

    #[test]
    fn fold_applies_the_four_event_arms() {
        let events = vec![
            event("permission/preset", &json!({ "preset": "read-only" })),
            event("sandbox/mode", &json!({ "mode": "workspace-write" })),
            event("approval/policy", &json!({ "policy": "never" })),
            event("turn/start", &json!({ "turn": 1 })),
            event("session/end-seed", &json!({})),
            event(
                "permission/preset",
                &json!({ "preset": "danger-full-access" }),
            ),
        ];
        let state = fold_permissions(&events).expect("fold");
        assert_eq!(state.knobs.preset.as_deref(), Some("danger-full-access"));
        assert_eq!(state.knobs.sandbox, Some(SandboxMode::WorkspaceWrite));
        assert_eq!(state.knobs.approval, Some(ApprovalPolicy::Never));
        assert!(state.seeded);

        let error = fold_permissions(&[event("sandbox/mode", &json!({ "mode": "wide-open" }))])
            .expect_err("invalid word fails closed");
        assert_eq!(
            error,
            "permission: sandbox/mode event carries an invalid mode word \"wide-open\""
        );
        let error = fold_permissions(&[event("approval/policy", &json!({ "policy": "always" }))])
            .expect_err("invalid word fails closed");
        assert_eq!(
            error,
            "permission: approval/policy event carries an invalid policy word \"always\""
        );
    }

    // derive: table matches, still-matching preset wins, custom.

    #[test]
    fn derive_matches_the_table_and_keeps_a_still_matching_selection() {
        let service = service();
        let knobs = |preset: Option<&str>,
                     sandbox: Option<crate::SandboxMode>,
                     approval: Option<crate::ApprovalPolicy>| {
            super::KnobState {
                preset: preset.map(str::to_owned),
                sandbox,
                approval,
            }
        };
        // Nulls default to the composition facts.
        assert_eq!(
            service.derive(&knobs(None, None, None), &SandboxMode::WorkspaceWrite),
            "workspace-write"
        );
        // A still-matching selection returns its own name.
        assert_eq!(
            service.derive(
                &knobs(
                    Some("danger-full-access"),
                    Some(SandboxMode::DangerFullAccess),
                    Some(ApprovalPolicy::Never)
                ),
                &SandboxMode::WorkspaceWrite
            ),
            "danger-full-access"
        );
        // A null approval defaults to the composition default, not the
        // selection's bundle: (danger, ask) matches nothing.
        assert_eq!(
            service.derive(
                &knobs(
                    Some("danger-full-access"),
                    Some(SandboxMode::DangerFullAccess),
                    None
                ),
                &SandboxMode::WorkspaceWrite
            ),
            CUSTOM_PRESET
        );
        // A stale selection falls through to the first configured match.
        assert_eq!(
            service.derive(
                &knobs(
                    Some("read-only"),
                    Some(SandboxMode::DangerFullAccess),
                    Some(ApprovalPolicy::Never)
                ),
                &SandboxMode::WorkspaceWrite
            ),
            "danger-full-access"
        );
        // No match is custom, never an error.
        assert_eq!(
            service.derive(
                &knobs(Some("read-only"), None, Some(ApprovalPolicy::Never)),
                &SandboxMode::WorkspaceWrite
            ),
            CUSTOM_PRESET
        );
    }

    // Constructor: the four dsh refusals verbatim, plus resolution.

    #[test]
    fn try_new_refuses_reserved_names_unconfined_executors_and_lost_defaults() {
        let mut reserved = table();
        reserved.push((CUSTOM_PRESET.to_owned(), reserved[0].1.clone()));
        let error = PermissionPresets::try_new(
            reserved,
            None,
            Some(&SandboxMode::WorkspaceWrite),
            ApprovalPolicy::Ask,
        )
        .expect_err("custom reserved");
        assert_eq!(
            error,
            "permission: \"custom\" is reserved for the derived not-a-preset state and cannot name a table entry"
        );

        let mut reserved = table();
        reserved.push((AUTO_PRESET.to_owned(), reserved[0].1.clone()));
        let error = PermissionPresets::try_new(
            reserved,
            None,
            Some(&SandboxMode::WorkspaceWrite),
            ApprovalPolicy::Ask,
        )
        .expect_err("auto reserved");
        assert_eq!(
            error,
            "permission: \"auto\" is reserved and cannot name a configured preset"
        );

        let error = PermissionPresets::try_new(Vec::new(), None, None, ApprovalPolicy::Ask)
            .expect_err("unconfined");
        assert_eq!(
            error,
            "permission: the mounted bash executor does not confine (no sandboxMode) — presets bundle a sandbox mode, so composing this plugin over an unconfined executor is a misconfiguration"
        );

        // An empty table with a mode leaves the composed default custom.
        let error = PermissionPresets::try_new(
            Vec::new(),
            None,
            Some(&SandboxMode::ReadOnly),
            ApprovalPolicy::Ask,
        )
        .expect_err("custom default");
        assert_eq!(
            error,
            "permission: composed sandbox and approval defaults match no preset; configure defaultPreset explicitly"
        );

        // An explicit default that names nothing refuses via resolve.
        let error = PermissionPresets::try_new(
            table(),
            Some("bogus".to_owned()),
            Some(&SandboxMode::WorkspaceWrite),
            ApprovalPolicy::Ask,
        )
        .expect_err("unknown default");
        assert_eq!(
            error,
            "permission: unknown preset \"bogus\" (known: read-only, workspace-write, danger-full-access)"
        );
    }

    #[test]
    fn resolve_option_of_and_catalog_report_the_table() {
        let service = service();
        assert_eq!(
            service.resolve("nope").expect_err("unknown"),
            "permission: unknown preset \"nope\" (known: read-only, workspace-write, danger-full-access)"
        );
        let option = service.option_of(CUSTOM_PRESET).expect("custom");
        assert_eq!(option.name, "Custom");
        assert_eq!(
            option.description.as_deref(),
            Some("Current sandbox and approval settings do not match a preset.")
        );
        // The baked table carries no labels: the key is the name.
        let option = service.option_of("read-only").expect("option");
        assert_eq!(option.value, "read-only");
        assert_eq!(option.name, "read-only");
        assert_eq!(option.description, None);

        let catalog = service
            .catalog(&FixedMode(SandboxMode::WorkspaceWrite))
            .expect("catalog");
        assert_eq!(catalog.default_preset, "workspace-write");
        assert_eq!(catalog.options.len(), 3);
        assert_eq!(catalog.default_options.len(), 3);
    }

    // apply/set: the preset event only on change, knobs through their
    // own write paths.

    struct FixedMode(SandboxMode);

    impl super::SandboxModeRead for FixedMode {
        fn sandbox_mode(&self) -> Result<SandboxMode, String> {
            Ok(self.0)
        }
    }

    struct RecordingApproval {
        calls: Mutex<Vec<(String, ApprovalPolicy)>>,
        fail: bool,
    }

    impl ApprovalSetPolicy for RecordingApproval {
        fn set_policy(&self, agent: &str, policy: ApprovalPolicy) -> Result<(), String> {
            if self.fail {
                return Err("set-policy refused".to_owned());
            }
            self.calls
                .lock()
                .expect("lock")
                .push((agent.to_owned(), policy));
            Ok(())
        }
    }

    #[test]
    fn set_writes_the_preset_event_then_changed_knobs() {
        let service = service();
        let log = FakeLog::new(vec![event(
            "permission/preset",
            &json!({ "preset": "read-only" }),
        )]);
        service
            .set(
                "s1",
                "danger-full-access",
                &log,
                &FixedMode(SandboxMode::ReadOnly),
            )
            .expect("set");
        assert_eq!(
            log.recorded(),
            vec![
                (
                    "s1".to_owned(),
                    "permission/preset".to_owned(),
                    json!({ "preset": "danger-full-access" })
                ),
                (
                    "s1".to_owned(),
                    "sandbox/mode".to_owned(),
                    json!({ "mode": "danger-full-access" })
                ),
                (
                    "s1".to_owned(),
                    "approval/policy".to_owned(),
                    json!({ "policy": "never" })
                ),
            ],
            "the set path writes approval through the free-function append"
        );

        // Selecting the effective preset again appends nothing.
        let log = FakeLog::new(vec![
            event("permission/preset", &json!({ "preset": "workspace-write" })),
            event("sandbox/mode", &json!({ "mode": "workspace-write" })),
            event("approval/policy", &json!({ "policy": "ask" })),
        ]);
        service
            .set(
                "s1",
                "workspace-write",
                &log,
                &FixedMode(SandboxMode::WorkspaceWrite),
            )
            .expect("no-op set");
        assert_eq!(log.recorded(), vec![]);
    }

    #[test]
    fn the_command_path_writes_approval_through_the_notice_seam() {
        let service = service();
        let log = FakeLog::new(Vec::new());
        let approval = RecordingApproval {
            calls: Mutex::new(Vec::new()),
            fail: false,
        };
        let outcome = service
            .command_permission(
                "s1",
                " danger-full-access ",
                &log,
                &FixedMode(SandboxMode::WorkspaceWrite),
                &approval,
            )
            .expect("command runs");
        assert_eq!(
            outcome,
            CommandOutcome::success("preset danger-full-access".to_owned())
        );
        assert_eq!(
            log.recorded(),
            vec![
                (
                    "s1".to_owned(),
                    "permission/preset".to_owned(),
                    json!({ "preset": "danger-full-access" })
                ),
                (
                    "s1".to_owned(),
                    "sandbox/mode".to_owned(),
                    json!({ "mode": "danger-full-access" })
                ),
            ],
            "the approval knob left the log: the notice seam carries it"
        );
        assert_eq!(
            *approval.calls.lock().expect("lock"),
            vec![("s1".to_owned(), ApprovalPolicy::Never)]
        );
    }

    #[test]
    fn the_command_settles_current_and_unknown_names() {
        let service = service();
        let log = FakeLog::new(Vec::new());
        let approval = RecordingApproval {
            calls: Mutex::new(Vec::new()),
            fail: false,
        };
        let outcome = service
            .command_permission(
                "s1",
                "  ",
                &log,
                &FixedMode(SandboxMode::ReadOnly),
                &approval,
            )
            .expect("empty input");
        assert_eq!(
            outcome,
            CommandOutcome::success(
                "current preset read-only (available: read-only, workspace-write, danger-full-access)"
                    .to_owned()
            )
        );
        let outcome = service
            .command_permission(
                "s1",
                "nope",
                &log,
                &FixedMode(SandboxMode::ReadOnly),
                &approval,
            )
            .expect("unknown name");
        assert_eq!(
            outcome,
            CommandOutcome::error(
                "unknown preset \"nope\" (available: read-only, workspace-write, danger-full-access)"
                    .to_owned()
            )
        );
    }

    // pin: the three dsh branches.

    #[test]
    fn pin_seeds_a_fresh_session_with_the_default_three_events() {
        let service = service();
        let log = FakeLog::new(Vec::new());
        service
            .pin_initial_permission("s1", &log, &FixedMode(SandboxMode::WorkspaceWrite))
            .expect("pin");
        assert_eq!(
            log.recorded(),
            vec![
                (
                    "s1".to_owned(),
                    "permission/preset".to_owned(),
                    json!({ "preset": "workspace-write" })
                ),
                (
                    "s1".to_owned(),
                    "sandbox/mode".to_owned(),
                    json!({ "mode": "workspace-write" })
                ),
                (
                    "s1".to_owned(),
                    "approval/policy".to_owned(),
                    json!({ "policy": "ask" })
                ),
            ]
        );
    }

    #[test]
    fn pin_fills_only_the_missing_facts_of_a_partial_session() {
        let service = service();
        // Only the sandbox knob exists and its bundle matches the
        // composition default approval: the effective preset backfills
        // the name, the live mode backfills nothing, the approval
        // default backfills the policy.
        let log = FakeLog::new(vec![event("sandbox/mode", &json!({ "mode": "read-only" }))]);
        service
            .pin_initial_permission("s1", &log, &FixedMode(SandboxMode::WorkspaceWrite))
            .expect("pin");
        assert_eq!(
            log.recorded(),
            vec![
                (
                    "s1".to_owned(),
                    "permission/preset".to_owned(),
                    json!({ "preset": "read-only" })
                ),
                (
                    "s1".to_owned(),
                    "approval/policy".to_owned(),
                    json!({ "policy": "ask" })
                ),
            ]
        );

        // A sandbox override that matches no bundle with the composed
        // approval stays unnamed (dsh: effective custom backfills
        // nothing); only the missing approval leg lands.
        let log = FakeLog::new(vec![event(
            "sandbox/mode",
            &json!({ "mode": "danger-full-access" }),
        )]);
        service
            .pin_initial_permission("s1", &log, &FixedMode(SandboxMode::WorkspaceWrite))
            .expect("pin");
        assert_eq!(
            log.recorded(),
            vec![(
                "s1".to_owned(),
                "approval/policy".to_owned(),
                json!({ "policy": "ask" })
            ),]
        );

        // A seeded session with every knob present gains nothing.
        let log = FakeLog::new(vec![
            event("permission/preset", &json!({ "preset": "read-only" })),
            event("sandbox/mode", &json!({ "mode": "read-only" })),
            event("approval/policy", &json!({ "policy": "ask" })),
            event("session/end-seed", &json!({})),
        ]);
        service
            .pin_initial_permission("s1", &log, &FixedMode(SandboxMode::WorkspaceWrite))
            .expect("pin");
        assert_eq!(log.recorded(), vec![]);
    }

    #[test]
    fn pin_refuses_a_stored_auto_identity() {
        let service = service();
        let log = FakeLog::new(vec![event(
            "permission/preset",
            &json!({ "preset": AUTO_PRESET }),
        )]);
        let error = service
            .pin_initial_permission("s1", &log, &FixedMode(SandboxMode::WorkspaceWrite))
            .expect_err("auto refuses");
        assert_eq!(
            error,
            "permission: cannot restore preset \"auto\" without its active integration"
        );
    }

    #[test]
    fn current_folds_the_log_and_derives() {
        let service = service();
        let log = FakeLog::new(vec![
            event("sandbox/mode", &json!({ "mode": "danger-full-access" })),
            event("approval/policy", &json!({ "policy": "never" })),
        ]);
        assert_eq!(
            service
                .current("s1", &log, &FixedMode(SandboxMode::WorkspaceWrite))
                .expect("current"),
            "danger-full-access"
        );
    }

    /// The self-read folds the whole log once and then only the tail: the
    /// second `current` asks the log for the events past the watermark
    /// (permissions-sandbox P3-12). The `stateOf` the review proposed would
    /// re-enter this activation's own fold endpoint (`STATUS_REENTRANCY`),
    /// so the owner keeps the watermark itself.
    #[test]
    fn the_self_read_folds_the_whole_log_once_and_then_only_the_tail() {
        let service = service();
        let log = FakeLog::new(vec![event("sandbox/mode", &json!({ "mode": "read-only" }))]);
        let mode = FixedMode(SandboxMode::WorkspaceWrite);
        assert_eq!(
            service.current("s1", &log, &mode).expect("first"),
            "read-only"
        );
        assert_eq!(log.reads(), vec![0], "the first read covers the whole log");
        // Two more knob events arrive; the second read asks for the tail
        // only and folds them onto the retained state.
        log.seed_push(event("sandbox/mode", &json!({ "mode": "workspace-write" })));
        log.seed_push(event("approval/policy", &json!({ "policy": "ask" })));
        assert_eq!(
            service.current("s1", &log, &mode).expect("second"),
            "workspace-write"
        );
        assert_eq!(
            log.reads(),
            vec![0, 1],
            "the warm read starts past the folded prefix (one event was folded)"
        );
        assert_eq!(service.session_count(), 1, "one entry per live session");
    }

    /// A `session/disposed` forgets the session's fold entry.
    #[test]
    fn forget_session_drops_the_fold_entry() {
        let service = service();
        let mode = FixedMode(SandboxMode::WorkspaceWrite);
        let log = FakeLog::new(vec![event("sandbox/mode", &json!({ "mode": "read-only" }))]);
        service.current("s1", &log, &mode).expect("current");
        assert_eq!(service.session_count(), 1);
        service.forget_session("s1");
        assert_eq!(service.session_count(), 0);
    }

    /// A pin whose read fails after the session was already disposed must
    /// not leave a cache entry behind: the create/dispose race would
    /// otherwise grow the table by one entry per race instead of keeping it
    /// bounded by the live sessions.
    #[test]
    fn a_failed_cold_fold_does_not_leave_an_entry_behind() {
        let service = service();
        let mode = FixedMode(SandboxMode::WorkspaceWrite);
        // The session is gone from the store: both reads refuse.
        let gone = FakeLog::gone();
        service
            .current("s1", &gone, &mode)
            .expect_err("the read refuses");
        assert_eq!(
            service.session_count(),
            0,
            "a fold that never landed keeps no entry"
        );
        // A warm entry whose refresh fails is reset and then dropped too:
        // the failed tail read discards the prefix it could not extend, so
        // the next use folds from the start instead of trusting a fold that
        // no longer matches the store.
        let log = FakeLog::new(vec![event("sandbox/mode", &json!({ "mode": "read-only" }))]);
        service.current("s1", &log, &mode).expect("warm");
        assert_eq!(service.session_count(), 1, "the warm fold landed");
        service
            .current("s1", &FakeLog::gone(), &mode)
            .expect_err("the tail read refuses");
        assert_eq!(
            service.session_count(),
            0,
            "a refresh that had to restart and failed leaves nothing"
        );
    }

    /// A header naming another incarnation resets a sideways entry even
    /// when the new log is no shorter than the old watermark.
    #[test]
    fn a_recreated_session_resets_the_fold_instead_of_trusting_the_watermark() {
        let service = service();
        let mode = FixedMode(SandboxMode::WorkspaceWrite);
        let first = FakeLog::new(vec![event("sandbox/mode", &json!({ "mode": "read-only" }))]);
        assert_eq!(
            service.current("s1", &first, &mode).expect("first"),
            "read-only"
        );
        // A different incarnation under the same id: its head events must
        // reach the state, so the entry folds them from the start.
        let second = FakeLog::new(vec![
            event("sandbox/mode", &json!({ "mode": "danger-full-access" })),
            event("approval/policy", &json!({ "policy": "never" })),
        ]);
        assert_eq!(
            service.current("s1", &second, &mode).expect("second"),
            "danger-full-access",
            "the re-created log's head events are folded"
        );
        assert_eq!(
            second.reads(),
            vec![1, 0],
            "the tail probe overruns, then the reset reads the new log from its start"
        );
        // The entry adopted the new identity: the NEXT read is a tail read
        // again, not a permanent whole-log re-read (the cost the fix
        // exists to remove).
        second.seed_push(event("approval/policy", &json!({ "policy": "never" })));
        assert_eq!(
            service.current("s1", &second, &mode).expect("third"),
            "danger-full-access"
        );
        assert_eq!(
            second.reads(),
            vec![1, 0, 2],
            "the warm read after a reset asks only for the tail"
        );
        // A THIRD incarnation whose log is longer than the watermark: the
        // entry must recognise it by identity (the adoption above), or it
        // would fold only the tail onto the previous incarnation's state.
        let third = FakeLog::new(vec![
            event("sandbox/mode", &json!({ "mode": "read-only" })),
            event("approval/policy", &json!({ "policy": "ask" })),
            event("approval/policy", &json!({ "policy": "never" })),
            event("approval/policy", &json!({ "policy": "ask" })),
        ]);
        assert_eq!(
            service.current("s1", &third, &mode).expect("third"),
            "read-only",
            "the third incarnation folds from its own head"
        );
    }

    #[test]
    fn the_baked_default_policy_follows_the_bundle_expression() {
        assert_eq!(
            baked_default_approval_policy_from(None),
            ApprovalPolicy::Ask
        );
        assert_eq!(
            baked_default_approval_policy_from(Some("workspace-write")),
            ApprovalPolicy::Ask
        );
        assert_eq!(
            baked_default_approval_policy_from(Some("danger-full-access")),
            ApprovalPolicy::Never
        );
    }
    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "the concurrency test keeps its gated log harness and interleaving assertions together"
    )]
    fn pin_and_set_are_serialized_per_session() {
        struct GateLog {
            events: Mutex<Vec<Value>>,
            first_read: Mutex<Option<std::sync::mpsc::Sender<()>>>,
            release: Mutex<std::sync::mpsc::Receiver<()>>,
            reads: std::sync::atomic::AtomicUsize,
        }
        impl super::SessionLog for GateLog {
            fn append(&self, _session: &str, type_name: &str, data: Value) -> Result<(), String> {
                self.events
                    .lock()
                    .expect("events")
                    .push(json!({ "type": type_name, "data": data }));
                Ok(())
            }
            fn read_from(&self, _session: &str, from: u64) -> Result<super::ColdLog, String> {
                let first = self.reads.fetch_add(1, std::sync::atomic::Ordering::AcqRel) == 0;
                if first {
                    let sender = self.first_read.lock().expect("first").take();
                    if let Some(tx) = sender {
                        let _ = tx.send(());
                    }
                    let _ = self
                        .release
                        .lock()
                        .expect("release")
                        .recv_timeout(std::time::Duration::from_secs(5));
                }
                let events = self
                    .events
                    .lock()
                    .expect("events")
                    .iter()
                    .skip(usize::try_from(from).unwrap_or(usize::MAX))
                    .cloned()
                    .collect::<Vec<_>>();
                let total = self.events.lock().expect("events").len() as u64;
                Ok(super::ColdLog {
                    events,
                    total: Some(total),
                    header: json!({ "id": "s1", "createdAt": 1 }),
                })
            }
        }
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let log = std::sync::Arc::new(GateLog {
            events: Mutex::new(Vec::new()),
            first_read: Mutex::new(Some(entered_tx)),
            release: Mutex::new(release_rx),
            reads: std::sync::atomic::AtomicUsize::new(0),
        });
        let mode = std::sync::Arc::new(FixedMode(SandboxMode::WorkspaceWrite));
        let shared_service = std::sync::Arc::new(service());
        let pin_service = std::sync::Arc::clone(&shared_service);
        let pin_log = std::sync::Arc::clone(&log);
        let pin_mode = std::sync::Arc::clone(&mode);
        let pin = std::thread::spawn(move || {
            pin_service.pin_initial_permission("s1", pin_log.as_ref(), pin_mode.as_ref())
        });
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("pin entered its read");
        let set_service = std::sync::Arc::clone(&shared_service);
        let set_log = std::sync::Arc::clone(&log);
        let set_mode = std::sync::Arc::clone(&mode);
        let set = std::thread::spawn(move || {
            set_service.set("s1", "read-only", set_log.as_ref(), set_mode.as_ref())
        });
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(
            log.events.lock().expect("events").is_empty(),
            "the set waits behind the pin operation"
        );
        assert_eq!(
            log.reads.load(std::sync::atomic::Ordering::Acquire),
            1,
            "only the pin has read so far"
        );
        let _ = release_tx.send(());
        pin.join().expect("pin joins").expect("pin succeeds");
        set.join().expect("set joins").expect("set succeeds");
        let events = log.events.lock().expect("events").clone();
        let sequence: Vec<(&str, &str)> = events
            .iter()
            .map(|event| {
                (
                    event["type"].as_str().expect("type"),
                    event["data"]["preset"]
                        .as_str()
                        .or_else(|| event["data"]["mode"].as_str())
                        .or_else(|| event["data"]["policy"].as_str())
                        .unwrap_or(""),
                )
            })
            .collect();
        assert_eq!(
            sequence,
            vec![
                ("permission/preset", "workspace-write"),
                ("sandbox/mode", "workspace-write"),
                ("approval/policy", "ask"),
                ("permission/preset", "read-only"),
                ("sandbox/mode", "read-only"),
            ],
            "the pin completes before the set writes"
        );
        assert_eq!(
            shared_service.operation_count(),
            0,
            "the finished operations reclaim their serial entry"
        );
    }

    #[test]
    fn failed_operations_do_not_leave_session_serials() {
        let service = service();
        let log = FakeLog::new(Vec::new());
        let mode = FixedMode(SandboxMode::WorkspaceWrite);
        let missing = service
            .set("s1", "missing", &log, &mode)
            .expect_err("unknown preset refuses");
        assert!(missing.contains("unknown preset"), "{missing}");
        assert_eq!(service.operation_count(), 0, "failed resolve reclaims");
        let unreadable = service
            .set("never-created", "read-only", &FakeLog::gone(), &mode)
            .expect_err("unreadable log refuses");
        assert_ne!(unreadable, "");
        assert_eq!(service.operation_count(), 0, "failed read reclaims");
    }
}

// Rust guideline compliant 2026-10-29
