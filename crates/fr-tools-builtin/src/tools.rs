// Rust guideline compliant 2026-10-29
//! The shell-tool bodies (dsh `tool-bash` + `tool-pwsh` `execute`,
//! `presentCall`, and `presentResult`, call-for-call twins).
//!
//! The bodies consume the executor, the registry, and the sibling
//! domains through one dependency-inverted seam ([`Seams`]): the wire
//! service implements it over the host vtable, and the tests script
//! it. The M1 composition always backs the tools with the job registry
//! (the job-backed registration is the only variant), so a foreground
//! call is a job the body waits on through the bounded wait face, and
//! the caller-abort kill reaches the job through the registry's
//! kill-by-tool-call face rather than through this plugin (whose
//! instance lock the blocked execute call holds).

use serde_json::{Value, json};

use crate::render;
use crate::shell_env::{Execution, FrozenEnv, ShellEnvRegistry};

/// The dsh `TOOL_ABORTED` code (dsh `tools` package constant).
pub const TOOL_ABORTED: &str = "TOOL_ABORTED";

/// The escalation words the twin bodies advertise and start with (the
/// dsh `ESCALATION_TARGETS` order).
const SHELL_ESCALATION_MODES: [&str; 2] = ["workspace-write", "danger-full-access"];

/// The bounded wait slice (milliseconds). The fr-shell instance lock
/// spans each wait call, so the body re-locks in slices of this size;
/// the fr-tools abort watcher's queued kill-by-tool-call lands in a
/// between-slice gap (the fr-wire jobs `METHOD_WAIT` contract).
const WAIT_SLICE_MS: f64 = 200.0;

/// The expiry grace (milliseconds): how long the wait keeps slicing
/// after the budget runs out so a kill requested just before exhaustion
/// lands before the promoted/preparation decision reads the job.
const WAIT_GRACE_MS: f64 = 300.0;

/// The body failure over the wire (dsh `HarnessError` projection).
#[derive(Debug, Clone)]
pub struct BodyError {
    /// The harness error code, when the failure is routable (abort).
    pub code: Option<String>,
    /// The remote error class name.
    pub name: String,
    /// The failure message.
    pub message: String,
}

impl BodyError {
    /// A plain (non-routable) failure (dsh plain `Error`).
    #[must_use]
    pub fn plain(message: impl Into<String>) -> Self {
        Self {
            code: None,
            name: "Error".to_owned(),
            message: message.into(),
        }
    }

    /// The typed-argument failure (dsh `ToolArgsError`): `INVALID_ARGS`
    /// with the `invalid arguments: ` message prefix.
    #[must_use]
    pub fn tool_args(message: impl Into<String>) -> Self {
        Self {
            code: Some(fr_tools::schema::INVALID_ARGS_CODE.to_owned()),
            name: "ToolArgsError".to_owned(),
            message: format!("invalid arguments: {}", message.into()),
        }
    }

    /// The structured caller-abort failure (dsh `toolAborted`).
    #[must_use]
    pub fn aborted() -> Self {
        Self {
            code: Some(TOOL_ABORTED.to_owned()),
            name: "AbortError".to_owned(),
            message: "tool call aborted".to_owned(),
        }
    }
}

/// The executor seam (dsh `ctx.shell.sandboxMode` reduced to the
/// policy-resolution face the bodies need; the mode read itself rides
/// the service's registration-time read).
pub trait PolicySeam: Send + Sync {
    /// Resolves the complete standing policy for one call.
    ///
    /// # Errors
    ///
    /// The policy service failure.
    fn resolve_policy(&self, session: Option<&str>) -> Result<Option<Value>, String>;
}

/// The approval seam (dsh `ctx.get('approval')` reduced to the ask
/// face [`fr_sandbox::escalation::EscalationApprover`] consumes).
pub trait ApprovalSeam: Send + Sync {
    /// Asks the human; the outcome word is the closed vocabulary.
    ///
    /// # Errors
    ///
    /// A transport failure (mapped to `unavailable` by the caller —
    /// the ask never throws).
    fn request(&self, ask: &fr_sandbox::escalation::EscalationAsk) -> Result<String, String>;

    /// Asks with the evaluated command/operation text the prompt and the
    /// session allowlist need (the additive answerer DTO field). The
    /// default ignores the subject for askers that carry none.
    ///
    /// # Errors
    ///
    /// The same transport failures as [`ApprovalSeam::request`].
    fn request_with_subject(
        &self,
        ask: &fr_sandbox::escalation::EscalationAsk,
        _subject: Option<&str>,
    ) -> Result<String, String> {
        self.request(ask)
    }
}

/// The composed cross-plugin seam the shell-tool bodies run through.
pub trait Seams: Send + Sync {
    /// The sandbox policy seam.
    fn policy(&self) -> &dyn PolicySeam;
    /// The approval seam.
    fn approval(&self) -> &dyn ApprovalSeam;
    /// The attachment-store seam (the `read_image` body; absent when
    /// the composition mounted no durable store).
    fn attachments(&self) -> Option<&dyn AttachmentSeam>;
    /// The model-metadata seam (the `read_image` route gate).
    fn llm(&self) -> Option<&dyn LlmSeam>;
    /// The routing-header seam (the `read_image` route gate).
    fn route_header(&self) -> Option<&dyn RouteHeaderSeam>;
    /// Reads one session header's origin (`"side"` for a side conversation).
    ///
    /// # Errors
    ///
    /// The persistence read refusal text.
    fn session_origin(&self, _session: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    /// Resolves one execution request (dsh `ctx.shell.resolve`).
    ///
    /// # Errors
    ///
    /// The executor's resolve refusal family.
    fn shell_resolve(&self, shell: &str, request: &Value) -> Result<Value, String>;
    /// Registers and starts one job (dsh `startJob`); the reply is the
    /// job id and the resolved workdir.
    ///
    /// # Errors
    ///
    /// The registry's admission refusal family.
    #[expect(
        clippy::too_many_arguments,
        reason = "the seam mirrors the dsh startJob closure shape: shell, spec, command, owner, call identity, and the escalation table"
    )]
    fn shell_start(
        &self,
        shell: &str,
        spec: &Value,
        command: &str,
        owner: Option<&str>,
        call_id: &str,
        root_call_id: &str,
        escalation_modes: &[&str],
    ) -> Result<(String, String), String>;
    /// Starts a foreground command whose caller will immediately await the
    /// job, reserving the awaited evidence before the producer can settle.
    ///
    /// # Errors
    ///
    /// The [`Self::shell_start`] refusal family.
    #[expect(
        clippy::too_many_arguments,
        reason = "the foreground twin keeps the shell_start parameter order verbatim"
    )]
    fn shell_start_awaited(
        &self,
        shell: &str,
        spec: &Value,
        command: &str,
        owner: Option<&str>,
        call_id: &str,
        root_call_id: &str,
        escalation_modes: &[&str],
    ) -> Result<(String, String), String> {
        self.shell_start(
            shell,
            spec,
            command,
            owner,
            call_id,
            root_call_id,
            escalation_modes,
        )
    }
    /// The absorbed process's foreground projection (dsh
    /// `process.result()`; fail-fast on an unsettled or never-started
    /// process).
    ///
    /// # Errors
    ///
    /// The projection's own failure family (the error texts classify
    /// the wait arms).
    fn shell_result(&self, job_id: &str) -> Result<Value, String>;
    /// Waits on one job until settlement or the timeout (dsh
    /// `registry.wait`; expiry returns the running view).
    ///
    /// # Errors
    ///
    /// An unknown or foreign job, or an invalid timeout.
    fn jobs_wait(&self, id: &str, timeout_ms: f64, caller: Option<&str>) -> Result<Value, String>;
    /// Reads one in-flight execution's caller-abort state (the `tools`
    /// abort-state face). Test seams default to not aborted.
    ///
    /// # Errors
    ///
    /// The wire refusal.
    fn abort_state(&self, _token: u64) -> Result<bool, String> {
        Ok(false)
    }
    /// One consuming read (dsh `registry.read`).
    ///
    /// # Errors
    ///
    /// An unknown or foreign job.
    fn jobs_read(&self, id: &str, caller: Option<&str>) -> Result<Value, String>;
    /// Lists the visible jobs in registration order (dsh
    /// `registry.list`; caller-owned plus unowned).
    ///
    /// # Errors
    ///
    /// The transport family.
    fn jobs_list(&self, caller: Option<&str>) -> Result<Value, String>;
    /// Projects one job without moving its cursor (dsh
    /// `registry.get`).
    ///
    /// # Errors
    ///
    /// An unknown or foreign job.
    fn jobs_get(&self, id: &str, caller: Option<&str>) -> Result<Value, String>;
    /// Kills one job (dsh `registry.kill`); the reply word rides
    /// through.
    ///
    /// # Errors
    ///
    /// An unknown or foreign job, or a failing cancel.
    fn jobs_kill(
        &self,
        id: &str,
        caller: Option<&str>,
        reason: Option<&str>,
    ) -> Result<String, String>;
    /// Removes one settled record (dsh `registry.remove`).
    ///
    /// # Errors
    ///
    /// An unknown or foreign job, or a still-running one.
    fn jobs_remove(&self, id: &str, caller: Option<&str>) -> Result<(), String>;
    /// The working-directory `ensure` (dsh
    /// `ctx.workingDirectory.ensure`).
    ///
    /// # Errors
    ///
    /// The minimal-arm failure family.
    fn working_directory_ensure(&self, agent: &str) -> Result<String, String>;
    /// The working-directory `set` (dsh `ctx.workingDirectory.set`).
    ///
    /// # Errors
    ///
    /// The dsh refusal family (the empty and not-a-directory texts).
    fn working_directory_set(&self, agent: &str, path: &str) -> Result<String, String>;
    /// The managed-environment snapshot (dsh `ctx.shellEnv.collect`).
    ///
    /// # Errors
    ///
    /// The collection refusal family.
    fn shell_env_collect(&self, agent: Option<&str>) -> Result<FrozenEnv, String>;
    /// Captures one path's current content as the turn's before snapshot
    /// (the `workspaceChanges#capture-before` wire twin of the dsh
    /// `fs/write-intent`/`fs/edit-intent` waterfall listener: the dsh
    /// captures inside the waterfall before the tool writes; the fr tool
    /// bodies call this synchronously before their `write_text`, the
    /// 2026-11-26 user ruling).
    ///
    /// The default is the no-workspace-changes deployment (the dsh shape
    /// without the plugin): a no-op the body carries on after. A live
    /// recorder's failure is equally non-blocking — capture is an
    /// observer, never a gate on the mutation.
    ///
    /// # Errors
    ///
    /// The transport refusal (the caller treats every answer as
    /// advisory and writes regardless).
    fn capture_before(&self, session: Option<&str>, path: &str) -> Result<(), String> {
        let _ = (session, path);
        Ok(())
    }
    /// Spawns one fully-specified subprocess and returns its handle id
    /// (dsh `ctx.subprocess.spawn`; the search tools' foreground runs).
    ///
    /// # Errors
    ///
    /// The spawn refusal family.
    fn subprocess_spawn(&self, spec: &Value) -> Result<String, String>;
    /// Reads one collected stream from a byte offset (dsh
    /// `handle.collected.*.readFrom`).
    ///
    /// # Errors
    ///
    /// The read refusal family.
    fn subprocess_read(&self, handle: &str, stream: &str, from: u64) -> Result<Value, String>;
    /// Settles one handle's exit facts under a bounded wait (dsh
    /// `handle.done`, sliced).
    ///
    /// # Errors
    ///
    /// The wait refusal family.
    fn subprocess_wait(&self, handle: &str, timeout_ms: f64) -> Result<Value, String>;
    /// Retires one settled handle row once the caller is done reading it
    /// (the dsh reference's row release: the fr table must be told, since
    /// nothing else knows the consumer has finished).
    ///
    /// # Errors
    ///
    /// The retire refusal family.
    fn subprocess_dispose(&self, handle: &str) -> Result<(), String>;
    /// Resolves a bare PATH name or absolute path to an executable (dsh
    /// has no analog: the packaged binary; the fr `FR_RIPGREP`/PATH
    /// resolution rides this face).
    ///
    /// # Errors
    ///
    /// The resolution refusal family.
    fn subprocess_resolve_executable(&self, command: &str) -> Result<String, String>;
    /// Persists one complete formatted result (dsh
    /// `ctx.spillStore.saveText`); `Ok(None)` is the absent backend (the
    /// dsh `ctx.get` miss), not a storage failure.
    ///
    /// # Errors
    ///
    /// The storage failure family (the dsh `saveText` rejection).
    fn spill_store_save_text(&self, save: &Value) -> Result<Option<Value>, String>;
    /// The terminals seam face (the six terminal tools and the
    /// persistent pair's band; absent when the composition mounts no
    /// terminals provider — the attachment-store judgment).
    fn terminals(&self) -> Option<&dyn TerminalSeams>;
}

/// The attachment-store seam (dsh `ctx.get('attachments')` reduced to
/// the two faces the `read_image` body consumes): the deployment's
/// image admission limits and the durable image save.
pub trait AttachmentSeam: Send + Sync {
    /// The admission limits snapshot (dsh `attachments.imageLimits`).
    ///
    /// # Errors
    ///
    /// The transport failure family.
    fn image_limits(&self) -> Result<Value, String>;
    /// Saves one image and replies the durable reference (dsh
    /// `attachments.saveImage`); the payload carries the base64 data,
    /// the declared media type, and the optional display name.
    ///
    /// # Errors
    ///
    /// The attachment-error document family (the wire
    /// `attachmentError` body) or the transport failure.
    fn save_image(&self, input: &Value) -> Result<Value, String>;
}

/// The model-metadata seam (dsh `ctx.get('llm')` reduced to the
/// resolve-model-info face the route gate consumes).
pub trait LlmSeam: Send + Sync {
    /// Resolves one route's exact model metadata (dsh
    /// `llm.resolveModelInfo`): the reply is the wire model info.
    ///
    /// # Errors
    ///
    /// The llm failure document (the wire `llmError` body).
    fn resolve_model_info(&self, provider: &str, model: &str) -> Result<Value, String>;
}

/// The routing-header seam (dsh `agent.session.requestHeader()`
/// reduced to the session-id read the route gate consumes).
pub trait RouteHeaderSeam: Send + Sync {
    /// Reads one session's latest `request/header` snapshot: the reply
    /// carries `{"header": ... | null}`.
    ///
    /// # Errors
    ///
    /// The transport failure family.
    fn request_header(&self, session: &str) -> Result<Value, String>;
}

/// The terminals seam (dsh `ctx.terminals` reduced to the wire band the
/// six tool bodies and the persistent pair consume; the fr-shell
/// registry's 3000+ face).
///
/// Sends split into start/wait/cancel/read slices the bodies drive;
/// spawn and close block through the backend's own bounds.
pub trait TerminalSeams: Send + Sync {
    /// Spawns one session (dsh `ctx.terminals.spawn`); the reply is the
    /// published snapshot plus motd.
    ///
    /// # Errors
    ///
    /// The registry's coded refusal family (`NO_BACKEND`,
    /// `OWNER_NOT_LIVE`, `SERVICE_DISPOSING`).
    fn spawn(&self, owner: &str, spec: &Value) -> Result<Value, String>;
    /// Starts the exclusive send (dsh `ctx.terminals.startSend`); the
    /// reply is `{}` and the operation face rides the three slice arms.
    ///
    /// # Errors
    ///
    /// The registry's coded refusal family (`NO_SESSION`,
    /// `SEND_ACTIVE`, closing).
    fn start_send(
        &self,
        owner: &str,
        session_id: &str,
        text: &str,
        submit: bool,
    ) -> Result<Value, String>;
    /// The bounded wait slice (dsh `operation.done` lowered); the reply
    /// is the settled result or `{settled: false}`.
    ///
    /// # Errors
    /// The transport family.
    fn send_wait(&self, owner: &str, session_id: &str, timeout_ms: u64) -> Result<Value, String>;
    /// Cancels one in-flight send (dsh `operation.cancel`).
    ///
    /// # Errors
    /// The transport family.
    fn send_cancel(&self, owner: &str, session_id: &str) -> Result<Value, String>;
    /// One consuming read of the in-flight send's delta (dsh
    /// `operation.readOutput`).
    ///
    /// # Errors
    /// The transport family.
    fn send_read(&self, owner: &str, session_id: &str) -> Result<Value, String>;
    /// One scrollback page (dsh `ctx.terminals.read`).
    ///
    /// # Errors
    /// The registry's coded refusal family (`NO_SESSION`).
    fn read(
        &self,
        owner: &str,
        session_id: &str,
        offset: Option<u64>,
        count: Option<u64>,
    ) -> Result<Value, String>;
    /// One signal delivery (dsh `ctx.terminals.signal`).
    ///
    /// # Errors
    /// The registry's coded refusal family.
    fn signal(&self, owner: &str, session_id: &str, signal: &str) -> Result<Value, String>;
    /// Closes one session (dsh `ctx.terminals.kill`); the reply word
    /// `{closed: bool}` rides through.
    ///
    /// # Errors
    /// The registry's coded refusal family.
    fn kill(&self, owner: &str, session_id: &str, reason: &str) -> Result<Value, String>;
    /// Lists the owner's sessions in publication order (dsh
    /// `ctx.terminals.list`).
    ///
    /// # Errors
    /// The transport family.
    fn list(&self, owner: &str) -> Result<Value, String>;
    /// The absorbed background send (dsh `jobs.start` lowered onto the
    /// terminals band); the reply carries the job id.
    ///
    /// # Errors
    /// The jobs admission refusal family.
    fn send_background(&self, payload: &Value) -> Result<Value, String>;
}

/// The attachment-store seam (dsh `ctx.get('attachments')` reduced to
/// The shell variant the bodies parameterize over (dsh's two tool
/// packages as one twin skeleton).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellVariant {
    /// The bash tool (`bash`).
    Bash,
    /// The pwsh tool (`pwsh`).
    Pwsh,
}

impl ShellVariant {
    /// The registered tool name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Pwsh => "pwsh",
        }
    }

    /// The job kind the absorbed start registers.
    #[must_use]
    pub const fn shell_word(self) -> &'static str {
        self.name()
    }

    /// The model-facing description (the dsh twin descriptions).
    #[must_use]
    pub fn description(self, escalation: bool) -> String {
        match self {
            Self::Bash => crate::schema::bash_description(),
            Self::Pwsh => crate::schema::pwsh_description(escalation),
        }
    }

    /// The `[stderr]`-section heading twin (the section title is
    /// shared; the variant exists for the pwsh table's example text).
    #[must_use]
    pub const fn command_word(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Pwsh => "PowerShell",
        }
    }
}

/// The parsed model arguments (dsh `BashToolArgs`/`PwshToolArgs`).
#[derive(Debug, Clone, Default)]
pub struct ShellArgs {
    /// The command source.
    pub command: String,
    /// The UI description.
    pub description: String,
    /// Timeout override.
    pub timeout_ms: Option<f64>,
    /// Working-directory override.
    pub workdir: Option<String>,
    /// Background request.
    pub run_in_background: bool,
    /// Escalation target.
    pub sandbox_permissions: Option<String>,
    /// Escalation reason.
    pub justification: Option<String>,
}

/// Parses the wire arguments object (absent keys stay absent; the
/// schema's declared types are re-checked at the value level).
#[must_use]
pub fn parse_args(arguments: &Value) -> ShellArgs {
    let word = |key: &str| {
        arguments
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    ShellArgs {
        command: word("command").unwrap_or_default(),
        description: word("description").unwrap_or_default(),
        timeout_ms: arguments.get("timeoutMs").and_then(Value::as_f64),
        workdir: word("workdir"),
        run_in_background: arguments.get("run_in_background").and_then(Value::as_bool)
            == Some(true),
        sandbox_permissions: word("sandbox_permissions"),
        justification: word("justification"),
    }
}

/// Validates the value constraints the parameter table cannot express
/// (dsh `validateBashArgs`).
///
/// The bash arm skips the escalation pairing when the requested mode
/// equals the effective one; the pwsh arm always pairs.
///
/// # Errors
///
/// The dsh refusal texts verbatim.
pub fn validate_args(
    variant: ShellVariant,
    args: &ShellArgs,
    effective_mode: Option<&str>,
    escalation_advertised: bool,
    background_enabled: bool,
) -> Result<(), BodyError> {
    if args.command.trim().is_empty() {
        return Err(BodyError::tool_args(
            "invalid command: expected a non-empty string",
        ));
    }
    if args.description.trim().is_empty() {
        return Err(BodyError::tool_args(
            "invalid description: expected a non-empty string",
        ));
    }
    if let Some(timeout) = args.timeout_ms
        && (!timeout.is_finite() || timeout <= 0.0)
    {
        return Err(BodyError::tool_args(format!(
            "invalid timeoutMs: expected a positive number, got {}",
            render::js_number_value(&json!(timeout))
        )));
    }
    // Unadvertised arguments reach execute (the schema checks advertised
    // keys only); the model fixes the call by dropping them, which makes
    // them argument errors (dsh `rejectUnadvertisedArgs`).
    let escalation_present = args.sandbox_permissions.is_some()
        || args
            .justification
            .as_deref()
            .is_some_and(|justification| !justification.trim().is_empty());
    if !escalation_advertised && escalation_present {
        return Err(BodyError::tool_args(
            "sandbox_permissions and justification are not available in this composition \
(no sandboxing executor to escalate)",
        ));
    }
    if !background_enabled && args.run_in_background {
        return Err(BodyError::tool_args(
            "run_in_background is disabled for this deployment (enableRunInBackground: false)",
        ));
    }
    if variant == ShellVariant::Bash
        && args.sandbox_permissions.is_some()
        && args.sandbox_permissions.as_deref() == effective_mode
    {
        return Ok(());
    }
    // The bash twin normalizes an empty justification away when no
    // escalation is requested (so a bare empty string passes); the pwsh
    // twin hands the raw pairing over and refuses the orphan.
    let justification = if variant == ShellVariant::Bash {
        match args.justification.as_deref() {
            Some(text) if text.trim().is_empty() && args.sandbox_permissions.is_none() => None,
            other => other,
        }
    } else {
        args.justification.as_deref()
    };
    fr_sandbox::escalation::validate_escalation_args(
        args.sandbox_permissions.as_deref(),
        justification,
    )
    .map_err(BodyError::plain)
}

/// The timeoutMs parameter's two description variants (dsh bakes the
/// promote fact at registration): the promote arm is the catalog-frozen
/// constant, the kill arm stays the composed source text.
///
/// The catalog documents the promote registration alone.
#[must_use]
pub fn timeout_ms_description(promote: bool) -> String {
    if promote {
        crate::catalog_gen::BASH_TIMEOUT_MS_PROMOTE_TEXT.to_owned()
    } else {
        "Timeout in milliseconds. The executor applies its configured default and cap, and kills \
the command on expiry."
            .to_owned()
    }
}

/// Resolves a relative per-call override against the session's current
/// directory (dsh `resolveWorkdir`; the bash twin string-joins, the
/// pwsh twin resolves `..` segments).
#[must_use]
pub fn resolve_workdir(
    variant: ShellVariant,
    model_workdir: Option<&str>,
    session_cwd: Option<&str>,
) -> Option<String> {
    let Some(model) = model_workdir else {
        return session_cwd.map(str::to_owned);
    };
    match session_cwd {
        Some(session) if !std::path::Path::new(model).is_absolute() => {
            Some(match variant {
                ShellVariant::Bash => format!("{session}/{model}"),
                // The pwsh twin normalizes dot segments (dsh
                // `path.resolve`).
                ShellVariant::Pwsh => normalize_join(session, model),
            })
        }
        _ => Some(model.to_owned()),
    }
}

/// Lexically joins and collapses `.`/`..` segments (the dsh pwsh twin's
/// `path.resolve(session, model)` shape).
#[must_use]
pub(crate) fn normalize_join(session: &str, model: &str) -> String {
    let joined_path = format!("{session}/{model}");
    let mut segments: Vec<&str> = Vec::new();
    for part in joined_path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    let joined = segments.join("/");
    if joined.starts_with('/') {
        joined
    } else {
        format!("/{joined}")
    }
}

/// The dsh `JSON.stringify` quoting.
fn quote(text: &str) -> String {
    Value::String(text.to_owned()).to_string()
}

/// Builds the executor request (dsh `ShellExecRequest` wire form: the
/// managed snapshot merges after the ordinary environment, the sandbox
/// policy rides when resolved).
#[must_use]
pub fn build_request(
    args: &ShellArgs,
    workdir: Option<&str>,
    env: &FrozenEnv,
    policy: Option<&Value>,
) -> Value {
    let mut request = serde_json::Map::new();
    request.insert("command".to_owned(), Value::String(args.command.clone()));
    if let Some(dir) = workdir {
        request.insert("workdir".to_owned(), Value::String(dir.to_owned()));
    }
    if let Some(timeout) = args.timeout_ms {
        request.insert("timeout_ms".to_owned(), json!(timeout));
    }
    request.insert("fr_env".to_owned(), env.to_json());
    if let Some(policy) = policy {
        request.insert("sandbox_policy".to_owned(), policy.clone());
    }
    Value::Object(request)
}

/// The approver bridge: the approval seam folded into the escalation
/// facet [`fr_sandbox::escalation::EscalationApprover`] consumes (every
/// transport failure resolves `unavailable` — the ask never throws).
pub(crate) struct SeamApprover<'a> {
    pub(crate) seam: &'a dyn ApprovalSeam,
    pub(crate) subject: Option<&'a str>,
}

impl fr_sandbox::escalation::EscalationApprover for SeamApprover<'_> {
    fn request(
        &self,
        ask: &fr_sandbox::escalation::EscalationAsk,
    ) -> fr_sandbox::escalation::EscalationOutcome {
        let Ok(word) = self.seam.request_with_subject(ask, self.subject) else {
            return fr_sandbox::escalation::EscalationOutcome::Unavailable;
        };
        fr_sandbox::escalation::EscalationOutcome::parse(&word)
            .unwrap_or(fr_sandbox::escalation::EscalationOutcome::Unavailable)
    }
}

/// The parsed canonical foreground value the body returns (the dsh
/// canonical projection plus the variant's `kind`; the bash twin
/// prepends the kind, the pwsh twin closes with it — the wire key order
/// each tool's wire form carries).
fn canonical_foreground(variant: ShellVariant, result: &Value, cwd: &str) -> Value {
    let mut value = serde_json::Map::new();
    let insert_kind = |map: &mut serde_json::Map<String, Value>| {
        map.insert("kind".to_owned(), Value::String("foreground".to_owned()));
    };
    if variant == ShellVariant::Bash {
        insert_kind(&mut value);
    }
    value.insert("cwd".to_owned(), Value::String(cwd.to_owned()));
    for key in [
        "exitCode",
        "signal",
        "timedOut",
        "aborted",
        "timeoutMs",
        "stdout",
        "stderr",
        "sandbox",
    ] {
        if let Some(field) = result.get(key) {
            value.insert(key.to_owned(), field.clone());
        }
    }
    if variant == ShellVariant::Pwsh {
        insert_kind(&mut value);
    }
    Value::Object(value)
}

/// Extracts the external kill reason the dsh `stopped` closure carried
/// (the fr-shell settlement merges it behind the base detail; see the
/// batch-2 design pins).
#[must_use]
pub fn stopped_reason(detail: Option<&str>) -> Option<String> {
    let detail = detail?;
    let (base, rest) = detail.split_once("; ")?;
    if base.starts_with("signal: ") || base == "killed before exit" {
        return Some(rest.to_owned());
    }
    None
}

/// The escalation arm (dsh `approveBashEscalation` twin): resolves a
/// `sandbox_permissions` request through the approval seam BEFORE
/// anything executes.
///
/// Unadvertised fields still reach execute (the schema checks
/// advertised keys only); the shared fail-closed sequence lives in
/// fr-sandbox.
fn resolve_escalation(
    variant: ShellVariant,
    seams: &dyn Seams,
    args: &ShellArgs,
    standing_policy: Option<&Value>,
    call_id: &str,
    agent: Option<&str>,
) -> Result<Option<fr_sandbox::seam::SandboxMode>, BodyError> {
    if !(args.sandbox_permissions.is_some() && args.justification.is_some()) {
        return Ok(None);
    }
    let standing = standing_policy.ok_or_else(|| {
        BodyError::tool_args(
            "sandbox_permissions and justification are not available in this composition \
(no sandboxing executor to escalate)",
        )
    })?;
    let effective = fr_sandbox::seam::SandboxMode::parse(
        standing
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or_default(),
    )
    .ok_or_else(|| BodyError::plain("the standing policy mode is not a sandbox mode"))?;
    let (Some(requested_mode), Some(justification)) =
        (args.sandbox_permissions.clone(), args.justification.clone())
    else {
        return Ok(None);
    };
    let request = fr_sandbox::escalation::EscalationRequest {
        requested_mode,
        justification,
        effective_mode: effective,
        subject: "command",
    };
    let agent_word = agent.ok_or_else(|| {
        BodyError::plain(
            "sandbox escalation requires approval, but the call has no agent to route it \
through",
        )
    })?;
    let approval = fr_sandbox::escalation::EscalationApproval {
        approver: Some(&SeamApprover {
            seam: seams.approval(),
            subject: Some(args.command.as_str()),
        }),
        agent: Some(agent_word),
        call_id,
        tool_name: variant.name(),
    };
    let granted = fr_sandbox::escalation::approve_escalation(&request, &approval)
        .map_err(BodyError::plain)?;
    Ok(Some(granted))
}

/// The background arm (dsh `run_in_background`): resolve without a
/// deadline, start detached, and return the handle at once.
fn start_background(
    variant: ShellVariant,
    seams: &dyn Seams,
    args: &ShellArgs,
    request: &Value,
    owner: Option<&str>,
    call_id: &str,
    root_call_id: &str,
) -> Result<Value, BodyError> {
    let mut background_request = request.clone();
    if let Some(object) = background_request.as_object_mut() {
        object.insert("on_expiry".to_owned(), Value::String("none".to_owned()));
    }
    let reply = seams
        .shell_resolve(variant.shell_word(), &background_request)
        .map_err(BodyError::plain)?;
    let spec = reply.get("spec").cloned().unwrap_or(Value::Null);
    let workdir = spec
        .get("workdir")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let (job_id, _) = seams
        .shell_start(
            variant.shell_word(),
            &spec,
            &args.command,
            owner,
            call_id,
            root_call_id,
            &SHELL_ESCALATION_MODES,
        )
        .map_err(BodyError::plain)?;
    Ok(json!({ "kind": "background", "jobId": job_id, "cwd": workdir }))
}

/// Executes one shell call (the dsh `execute` twin; the job-backed
/// path is the only path — the M1 composition always has `jobs`).
///
/// # Errors
///
/// The validation, escalation, working-directory, and registry refusal
/// families, and the structured caller-abort failure.
#[expect(
    clippy::too_many_arguments,
    reason = "the dsh execute body carries the call identity plus the shell config"
)]
pub fn execute(
    variant: ShellVariant,
    seams: &dyn Seams,
    env_registry: &ShellEnvRegistry,
    arguments: &Value,
    call_id: &str,
    root_call_id: &str,
    agent: Option<&str>,
    enable_run_in_background: bool,
) -> Result<Value, BodyError> {
    let args = parse_args(arguments);
    let escalation_modes = SHELL_ESCALATION_MODES;
    // The standing policy resolves first for bash (the validation arm
    // reads its mode); pwsh validates before touching the service.
    let standing_policy = if variant == ShellVariant::Bash {
        seams
            .policy()
            .resolve_policy(agent)
            .map_err(BodyError::plain)?
    } else {
        None
    };
    let effective_mode = standing_policy
        .as_ref()
        .and_then(|policy| policy.get("mode"))
        .and_then(Value::as_str);
    validate_args(
        variant,
        &args,
        effective_mode,
        standing_policy.is_some(),
        enable_run_in_background,
    )?;
    let standing_policy = if variant == ShellVariant::Pwsh {
        seams
            .policy()
            .resolve_policy(agent)
            .map_err(BodyError::plain)?
    } else {
        standing_policy
    };
    let approved_mode = resolve_escalation(
        variant,
        seams,
        &args,
        standing_policy.as_ref(),
        call_id,
        agent,
    )?;
    let policy = match (&standing_policy, approved_mode) {
        (Some(standing), Some(mode)) => {
            let mut merged = standing.clone();
            if let Some(object) = merged.as_object_mut() {
                object.insert("mode".to_owned(), Value::String(mode.as_str().to_owned()));
            }
            Some(merged)
        }
        (Some(standing), None) => Some(standing.clone()),
        (None, _) => None,
    };
    let session_cwd = match agent {
        Some(agent) => Some(
            seams
                .working_directory_ensure(agent)
                .map_err(BodyError::plain)?,
        ),
        None => None,
    };
    let workdir = resolve_workdir(variant, args.workdir.as_deref(), session_cwd.as_deref());
    let env = env_registry
        .collect(&Execution {
            agent: agent.map(str::to_owned),
        })
        .map_err(BodyError::plain)?;
    let request = build_request(&args, workdir.as_deref(), &env, policy.as_ref());
    let owner = agent;
    if args.run_in_background {
        return start_background(
            variant,
            seams,
            &args,
            &request,
            owner,
            call_id,
            root_call_id,
        );
    }
    // The foreground call is a job the body waits on (dsh promote path;
    // the admission-refused fallback runs under the deadline kill — the
    // start refusal surfaces as the error result).
    let (job_id, spec_workdir, spec_timeout) = start_foreground(
        variant,
        seams,
        &args,
        &request,
        owner,
        call_id,
        root_call_id,
    )?;
    wait_on_job(
        seams,
        variant,
        &job_id,
        owner,
        spec_timeout,
        &spec_workdir,
        policy.as_ref(),
        &escalation_modes,
    )
}

/// The foreground arm's resolve and start (dsh promote path): the
/// resolved spec loses its deadline (the job carries the wait), and the
/// registry admission refusal surfaces as the error result.
fn start_foreground(
    variant: ShellVariant,
    seams: &dyn Seams,
    args: &ShellArgs,
    request: &Value,
    owner: Option<&str>,
    call_id: &str,
    root_call_id: &str,
) -> Result<(String, String, f64), BodyError> {
    let mut foreground_request = request.clone();
    if let Some(object) = foreground_request.as_object_mut() {
        object.insert("on_expiry".to_owned(), Value::String("none".to_owned()));
    }
    let reply = seams
        .shell_resolve(variant.shell_word(), &foreground_request)
        .map_err(BodyError::plain)?;
    let spec = reply.get("spec").cloned().unwrap_or(Value::Null);
    let spec_workdir = spec
        .get("workdir")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let spec_timeout = spec
        .get("timeout_ms")
        .and_then(Value::as_f64)
        .unwrap_or_default();
    let (job_id, _) = seams
        .shell_start_awaited(
            variant.shell_word(),
            &spec,
            &args.command,
            owner,
            call_id,
            root_call_id,
            &SHELL_ESCALATION_MODES,
        )
        .map_err(BodyError::plain)?;
    Ok((job_id, spec_workdir, spec_timeout))
}

/// Waits on the registered foreground command until it settles or the
/// timeout promotes it (dsh `waitOnJob`).
///
/// # Errors
///
/// The preparation-timeout arm: nothing is running to keep, so the stop
/// runs on this call's account and the settled empty result is what the
/// executor's own deadline would have given (dsh
/// `timed out during preparation`).
fn preparation_timeout_value(
    seams: &dyn Seams,
    job_id: &str,
    owner: Option<&str>,
    timeout_ms: f64,
    spec_workdir: &str,
    policy: Option<&Value>,
) -> Result<Value, BodyError> {
    seams
        .jobs_kill(job_id, owner, Some("timed out during preparation"))
        .map_err(BodyError::plain)?;
    let _ = seams.jobs_wait(job_id, timeout_ms.max(5_000.0), owner);
    let _ = seams.jobs_remove(job_id, owner);
    let mut empty = serde_json::Map::new();
    empty.insert("kind".to_owned(), Value::String("foreground".to_owned()));
    empty.insert("cwd".to_owned(), Value::String(spec_workdir.to_owned()));
    empty.insert("exitCode".to_owned(), Value::Null);
    empty.insert("signal".to_owned(), Value::Null);
    empty.insert("timedOut".to_owned(), Value::Bool(true));
    empty.insert("aborted".to_owned(), Value::Bool(false));
    empty.insert("timeoutMs".to_owned(), json!(timeout_ms));
    empty.insert(
        "stdout".to_owned(),
        json!({ "text": "", "truncated": false }),
    );
    empty.insert(
        "stderr".to_owned(),
        json!({ "text": "", "truncated": false }),
    );
    if let Some(mode) = policy
        .and_then(|policy| policy.get("mode"))
        .and_then(Value::as_str)
    {
        empty.insert(
            "sandbox".to_owned(),
            json!({ "mode": mode, "denied": false }),
        );
    }
    Ok(Value::Object(empty))
}

/// The arms' refusal families and the structured caller-abort failure.
/// One bounded wait slice (the fr-shell instance lock spans each call,
/// so the body re-locks in bounded slices).
fn slice_wait(
    seams: &dyn Seams,
    job_id: &str,
    owner: Option<&str>,
    slice_ms: f64,
) -> Result<Value, BodyError> {
    seams
        .jobs_wait(job_id, slice_ms, owner)
        .map_err(BodyError::plain)
}

/// Whether the view still reports an unsettled job.
fn still_running(view: &Value) -> bool {
    matches!(
        view.get("status").and_then(Value::as_str),
        Some("running" | "stopping")
    )
}

/// The sliced wait (the fr-wire jobs `METHOD_WAIT` contract: slice waits
/// only, because the fr-shell instance lock spans each call): bounded
/// logical slices keep the lock free between calls, which is what lets
/// the fr-tools abort watcher's queued kill-by-tool-call land while this
/// call still waits — dsh rejects the wait itself on abort, and here the
/// kill surfaces as the settled killed view the settled arm maps. The
/// expiry grace then absorbs a kill still in flight at budget exhaustion
/// so a dying call never promotes (the residual race — an abort inside
/// the grace window itself — is carrier plumbing bounded by the watcher
/// poll interval).
#[expect(
    clippy::too_many_arguments,
    reason = "the arms mirror the dsh waitOnJob closure captures: the job identity, the wait budget, the resolved spec facts, and the advertised escalation table"
)]
fn wait_on_job(
    seams: &dyn Seams,
    variant: ShellVariant,
    job_id: &str,
    owner: Option<&str>,
    timeout_ms: f64,
    spec_workdir: &str,
    policy: Option<&Value>,
    escalation_modes: &[&str],
) -> Result<Value, BodyError> {
    let wait_slice = timeout_ms.min(WAIT_SLICE_MS);
    let mut view = slice_wait(seams, job_id, owner, wait_slice)?;
    let mut consumed = wait_slice;
    while still_running(&view) {
        let budget_left = timeout_ms - consumed;
        if budget_left <= 0.0 {
            break;
        }
        let slice = budget_left.min(WAIT_SLICE_MS);
        view = slice_wait(seams, job_id, owner, slice)?;
        consumed += slice;
    }
    if still_running(&view) {
        // The expiry grace: a kill requested just before budget
        // exhaustion is still queued on the instance lock; the grace
        // slices free the lock until it lands (the next slice then reads
        // the settled killed view) or the grace itself runs out.
        let mut grace_left = WAIT_GRACE_MS;
        loop {
            if grace_left <= 0.0 {
                break;
            }
            let slice = grace_left.min(WAIT_SLICE_MS);
            view = slice_wait(seams, job_id, owner, slice)?;
            if !still_running(&view) {
                break;
            }
            grace_left -= slice;
        }
    }
    if still_running(&view) {
        // The wait expired. Nothing running to keep when the spawn never
        // published: the deadline's preparation timeout, with the empty
        // settled result the executor's own deadline would have given.
        let published = match seams.shell_result(job_id) {
            Ok(_) => true,
            Err(error) => {
                if error.contains("process did not start") {
                    false
                } else if error.contains("has not settled") {
                    true
                } else {
                    return Err(BodyError::plain(error));
                }
            }
        };
        if !published {
            let value =
                preparation_timeout_value(seams, job_id, owner, timeout_ms, spec_workdir, policy)?;
            return Ok(value);
        }
        // The job keeps running: one consuming read seeds the promoted
        // hand-off, so job_output continues exactly where this result
        // stops (the live promotion carries no sandbox notes — the dsh
        // proc.sandbox exists only after settlement).
        let read = seams.jobs_read(job_id, owner).map_err(BodyError::plain)?;
        let delta = ring_delta(read.get("chunks"));
        let lossy = read.get("lossy").and_then(Value::as_bool) == Some(true);
        let spill_paths: Vec<String> = read
            .pointer("/job/output/spillPaths")
            .and_then(Value::as_array)
            .map(|paths| {
                paths
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let output = render::render_job_read(&delta, lossy, &spill_paths, None, escalation_modes);
        return Ok(json!({
            "kind": "promoted",
            "cwd": spec_workdir,
            "jobId": job_id,
            "timeoutMs": timeout_ms,
            "output": output,
        }));
    }
    // Settled while the call waited: the model never saw the id, so the
    // record leaves the registry with this result.
    let detail = view
        .get("detail")
        .and_then(Value::as_str)
        .map(str::to_owned);
    // The caller-abort kill (the reason the abort propagation face
    // kills with) maps to the structured abort, never a result value.
    if detail.as_deref() == Some("tool call aborted")
        || detail
            .as_deref()
            .is_some_and(|text| text.ends_with("; tool call aborted"))
    {
        let _ = seams.jobs_remove(job_id, owner);
        return Err(BodyError::aborted());
    }
    let result = match seams.shell_result(job_id) {
        Ok(result) => result,
        Err(error) => {
            // No process was published: the starter failed before the
            // spawn, and the job's terminal detail is the failure the
            // foreground projection would have rejected with.
            let _ = seams.jobs_remove(job_id, owner);
            return Err(BodyError::plain(detail.unwrap_or(error)));
        }
    };
    let _ = seams.jobs_remove(job_id, owner);
    let mut value = canonical_foreground(variant, &result, spec_workdir);
    if let Some(reason) = stopped_reason(detail.as_deref()) {
        value
            .as_object_mut()
            .expect("a freshly built object")
            .insert("stopped".to_owned(), Value::String(reason));
    }
    Ok(value)
}

/// Merges the read chunks into the shell tools' rendered delta (dsh
/// `ringDelta`): stdout chunks in order, then every stderr chunk in one
/// `[stderr]` section.
#[must_use]
pub fn ring_delta(chunks: Option<&Value>) -> String {
    let Some(chunks) = chunks.and_then(Value::as_array) else {
        return String::new();
    };
    let mut out = String::new();
    let mut err = String::new();
    for chunk in chunks {
        let text = chunk
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if chunk.get("channel").and_then(Value::as_str) == Some("stderr") {
            err.push_str(text);
        } else {
            out.push_str(text);
        }
    }
    if err.is_empty() {
        return out;
    }
    let separator = if !out.is_empty() && !out.ends_with('\n') {
        "\n"
    } else {
        ""
    };
    format!("{out}{separator}[stderr]\n{err}")
}

/// Presents the pending call (dsh `presentBashCall` twin): a background
/// request is a generic execute card; a foreground call is a terminal
/// card carrying the command, the description, and the per-call cwd.
#[must_use]
pub fn present_call(arguments: &Value) -> Value {
    let command = arguments
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let description = arguments
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if arguments.get("run_in_background").and_then(Value::as_bool) == Some(true) {
        return json!({
            "card": "generic",
            "title": command,
            "kind": "execute",
            "rawInput": command,
            "content": [{ "type": "text", "text": description }],
        });
    }
    let mut card = serde_json::Map::new();
    card.insert("card".to_owned(), Value::String("terminal".to_owned()));
    card.insert("title".to_owned(), Value::String(command.to_owned()));
    card.insert(
        "description".to_owned(),
        Value::String(description.to_owned()),
    );
    if let Some(cwd) = arguments.get("workdir") {
        card.insert("cwd".to_owned(), cwd.clone());
    }
    Value::Object(card)
}

/// Presents the completed result (dsh `presentBashResult` twin).
///
/// Background acknowledgements, promotions, and errors render as
/// generic fenced output without an exit pill; a settled foreground run
/// renders as a terminal card whose exit marker becomes the pill.
#[must_use]
pub fn present_result(arguments: &Value, result: &Value) -> Option<Value> {
    let content = result.get("content")?.as_array()?;
    if content.len() != 1 {
        return None;
    }
    let block = content.first()?;
    if block.get("type").and_then(Value::as_str) != Some("text") {
        return None;
    }
    let raw = block.get("text").and_then(Value::as_str)?;
    let is_background = arguments.get("run_in_background").and_then(Value::as_bool) == Some(true);
    let is_promoted = result
        .get("value")
        .and_then(|value| value.get("kind"))
        .and_then(Value::as_str)
        == Some("promoted");
    let is_error = result.get("isError").and_then(Value::as_bool) == Some(true);
    if is_background || is_promoted || is_error {
        let trimmed = raw.trim_end_matches('\n');
        return Some(json!({
            "card": "generic",
            "content": [{ "type": "text", "text": format!("```console\n{trimmed}\n```") }],
        }));
    }
    // The exit marker becomes the card's exit pill, so it leaves the
    // output body.
    match render::parse_exit_status(raw) {
        render::ParsedExitStatus::Signal { body, signal } => Some(json!({
            "card": "terminal",
            "output": body,
            "signal": signal,
        })),
        render::ParsedExitStatus::ExitCode { body, code } => {
            if code == 0 {
                Some(json!({ "card": "terminal", "output": body }))
            } else {
                Some(json!({ "card": "terminal", "output": body, "exitCode": code }))
            }
        }
    }
}

/// Quotes a path the dsh refusal way (the `JSON.stringify` form).
#[must_use]
pub fn quote_value(text: &str) -> String {
    quote(text)
}

#[cfg(test)]
mod tests;
