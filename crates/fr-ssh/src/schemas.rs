// Rust guideline compliant 2026-12-19
//! Strict JSON shapes shared by the SSH helper request/response protocol
//! (dsh `packages/ssh/ssh/src/schemas.ts` and the client-side sandbox facts
//! schema).
//!
//! Field names stay camelCase verbatim as protocol wire content.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A remote POSIX absolute path; spelling is preserved until remote
/// canonicalization.
pub type RemotePath = String;
/// Explicit child environment; `None` is an environment tombstone.
pub type Environment = BTreeMap<String, Option<String>>;

/// Validates a remote absolute POSIX path.
///
/// # Errors
///
/// Returns a shape message when the string is empty, relative, or contains
/// a NUL byte.
pub fn validate_remote_path(value: &str, field: &str) -> Result<(), String> {
    if value.is_empty() || !value.starts_with('/') || value.contains('\0') {
        return Err(format!("{field}: expected an absolute POSIX path"));
    }
    Ok(())
}

fn validate_sha256(value: &str, field: &str) -> Result<(), String> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(format!("{field}: expected a lowercase SHA-256 hex digest"));
    }
    Ok(())
}

/// A filesystem identity returned by the remote filesystem provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Target {
    /// Opaque canonical target key (remote POSIX path).
    pub target_key: RemotePath,
    /// Model/UI display path.
    pub display_path: String,
}

impl Target {
    /// Validates the target key spelling.
    ///
    /// # Errors
    ///
    /// Returns the path-shape refusal.
    pub fn validate(&self) -> Result<(), String> {
        validate_remote_path(&self.target_key, "target.targetKey")
    }
}

/// Remote metadata observation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Info {
    /// Opaque freshness token.
    pub version: String,
    /// Entry kind (`file`, `directory`, `other`).
    #[serde(rename = "type")]
    pub kind: String,
    /// Byte size of a regular file, when reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}

/// Metadata that preserves a final symlink.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PathInfo {
    /// Opaque freshness token.
    pub version: String,
    /// Entry kind (`file`, `directory`, `symlink`, `other`).
    #[serde(rename = "type")]
    pub kind: String,
    /// Byte size of a regular file, when reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}

/// A resolved file-effect policy; the remote helper owns path
/// canonicalization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Policy {
    /// File-effect mode.
    pub mode: String,
    /// Absolute workspace root in the remote world.
    pub workspace_root: RemotePath,
    /// Opaque calling-session identity, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Extra writable directories in the remote world, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_writable_roots: Option<Vec<RemotePath>>,
}

impl Policy {
    /// Validates mode and root spelling.
    ///
    /// # Errors
    ///
    /// Returns the shape refusal.
    pub fn validate(&self) -> Result<(), String> {
        if !matches!(
            self.mode.as_str(),
            "read-only" | "workspace-write" | "danger-full-access"
        ) {
            return Err("policy.mode: unknown sandbox mode".to_owned());
        }
        validate_remote_path(&self.workspace_root, "policy.workspaceRoot")
    }
}

/// One complete directory entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Entry {
    /// Basename.
    pub name: String,
    /// Entry kind.
    #[serde(rename = "type")]
    pub kind: String,
    /// Resolved child target.
    pub target: Target,
    /// Opaque freshness token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Byte size, when reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}

/// Guarded write intent (the protocol's camelCase union spelling).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum WriteIntent {
    /// Create only when absent.
    #[serde(rename = "createIfAbsent")]
    CreateIfAbsent,
    /// Replace only when the version matches.
    #[serde(rename = "replaceIfVersion")]
    ReplaceIfVersion {
        /// Expected version.
        version: String,
    },
}

/// Literal text edit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Edit {
    /// Literal text to find.
    pub old_string: String,
    /// Replacement text.
    pub new_string: String,
    /// Replace every match instead of requiring one.
    pub replace_all: bool,
}

/// Atomic write observation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WriteResult {
    /// `create` or `update`.
    pub operation: String,
    /// Version after the write.
    pub version: String,
    /// LF-normalized prior content, or `null`.
    pub before: Option<String>,
    /// LF-normalized content after the write.
    pub after: String,
}

/// Atomic edit observation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EditResult {
    /// Version after the edit.
    pub version: String,
    /// LF-normalized prior content.
    pub before: String,
    /// LF-normalized content after the edit.
    pub after: String,
}

/// Bounded collection request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Collection {
    /// In-memory tail byte cap.
    pub max_bytes: u64,
    /// Optional complete spill cap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spill: Option<Spill>,
}

/// Spill-file byte cap.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Spill {
    /// Whole-stream spill cap.
    pub max_bytes: u64,
}

/// Ordinary or terminal stdio request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpawnStdio {
    /// Stdin disposition: `"ignore"`, `"pipe"`, or `{"data": "..."}`.
    pub stdin: Value,
    /// Stdout disposition: `"pipe"`, `"inherit"`, or a collection object.
    pub stdout: Value,
    /// Stderr disposition: `"pipe"`, `"inherit"`, or a collection object.
    pub stderr: Value,
    /// Optional control channel request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control: Option<String>,
}

/// Terminal request shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalRequest {
    /// Caller's terminal type (for example `xterm-256color`).
    pub terminal_type: String,
    /// Rows.
    pub rows: u64,
    /// Columns.
    pub cols: u64,
    /// Whether shell activity observation is enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_activity: Option<bool>,
}

/// Ordinary or terminal process requested by a trusted SSH client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpawnRequest {
    /// Executable and arguments.
    pub argv: Vec<String>,
    /// Remote working directory.
    pub cwd: RemotePath,
    /// Explicit environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<Environment>,
    /// Termination grace in milliseconds.
    pub grace_ms: u64,
    /// Ordinary stdio selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdio: Option<SpawnStdio>,
    /// Terminal selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<TerminalRequest>,
}

impl SpawnRequest {
    /// Validates the strict spawn request.
    ///
    /// # Errors
    ///
    /// Returns the shape refusal.
    pub fn validate(&self) -> Result<(), String> {
        if self.argv.is_empty() || self.argv.iter().any(|arg| arg.contains('\0')) {
            return Err("argv must be a non-empty array of strings without NUL".to_owned());
        }
        validate_remote_path(&self.cwd, "cwd")?;
        if self.grace_ms == 0 || self.grace_ms > 2_147_483_647 {
            return Err("graceMs must be a positive int32".to_owned());
        }
        if self.stdio.is_some() == self.terminal.is_some() {
            return Err("select ordinary or terminal execution".to_owned());
        }
        if let Some(stdio) = &self.stdio {
            validate_stdio(stdio)?;
        }
        if let Some(terminal) = &self.terminal
            && (terminal.terminal_type.is_empty() || terminal.rows == 0 || terminal.cols == 0)
        {
            return Err("terminal requires terminalType, rows and cols".to_owned());
        }
        Ok(())
    }
}

fn validate_stdio(stdio: &SpawnStdio) -> Result<(), String> {
    match &stdio.stdin {
        Value::String(word) if word == "ignore" || word == "pipe" => {}
        Value::Object(object)
            if object.len() == 1 && object.get("data").is_some_and(Value::is_string) => {}
        _ => return Err("stdio.stdin must be ignore, pipe, or {data}".to_owned()),
    }
    for (field, mode) in [("stdout", &stdio.stdout), ("stderr", &stdio.stderr)] {
        match mode {
            Value::String(word) if word == "pipe" || word == "inherit" => {}
            Value::Object(_) => {
                let parsed: Collection = serde_json::from_value(mode.clone())
                    .map_err(|error| format!("stdio.{field}: {error}"))?;
                if parsed.max_bytes == 0 {
                    return Err(format!("stdio.{field}.maxBytes must be positive"));
                }
                if let Some(spill) = parsed.spill
                    && spill.max_bytes == 0
                {
                    return Err(format!("stdio.{field}.spill.maxBytes must be positive"));
                }
            }
            _ => return Err(format!("stdio.{field} has an invalid disposition")),
        }
    }
    if let Some(control) = &stdio.control
        && control != "pipe"
    {
        return Err("stdio.control must be pipe".to_owned());
    }
    Ok(())
}

/// Connection handshake response binding sockets and workspace to one
/// helper process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Hello {
    /// Protocol version.
    pub protocol: u32,
    /// Helper entry digest.
    pub hash: String,
    /// Helper runtime kind.
    pub kind: String,
    /// Helper host platform.
    pub platform: String,
    /// Helper runtime version label (dsh `nodeVersion`).
    pub node_version: String,
    /// Helper executable path.
    pub executable: RemotePath,
    /// Private stream-root directory.
    pub root: RemotePath,
    /// Canonical default workspace.
    pub workspace: RemotePath,
    /// Optional verified PTC bootstrap digest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bootstrap_hash: Option<String>,
}

impl Hello {
    /// Validates the strict handshake response.
    ///
    /// # Errors
    ///
    /// Returns the shape refusal (including a protocol mismatch).
    pub fn validate(&self) -> Result<(), String> {
        if self.protocol != super::protocol::SSH_PROTOCOL_VERSION {
            return Err("Invalid SSH helper protocol version".to_owned());
        }
        validate_sha256(&self.hash, "hello.hash")?;
        if !matches!(self.kind.as_str(), "node-script" | "executable") {
            return Err("hello.kind is not recognized".to_owned());
        }
        if !matches!(self.platform.as_str(), "linux" | "darwin") {
            return Err("hello.platform is not recognized".to_owned());
        }
        validate_remote_path(&self.executable, "hello.executable")?;
        validate_remote_path(&self.root, "hello.root")?;
        validate_remote_path(&self.workspace, "hello.workspace")?;
        if let Some(hash) = &self.bootstrap_hash {
            validate_sha256(hash, "hello.bootstrapHash")?;
        }
        Ok(())
    }
}

/// A stream endpoint's private coordinates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StreamEndpoint {
    /// Absolute socket path on the remote host.
    pub path: RemotePath,
    /// 256-bit lowercase-hex capability.
    pub capability: String,
}

impl StreamEndpoint {
    /// Validates path and capability spelling.
    ///
    /// # Errors
    ///
    /// Returns the shape refusal.
    pub fn validate(&self) -> Result<(), String> {
        validate_remote_path(&self.path, "endpoint.path")?;
        validate_sha256(&self.capability, "endpoint.capability")
    }
}

/// Prepared process and its independently authenticated stream endpoints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Prepared {
    /// Process reservation identity (UUID).
    pub id: String,
    /// Channel endpoints keyed by `stdin`, `stdout`, `stderr`, `control`,
    /// `terminal`.
    pub streams: BTreeMap<String, StreamEndpoint>,
}

/// Direct process exit facts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Outcome {
    /// Exit code, or `None` when terminated by a signal.
    pub exit_code: Option<i32>,
    /// Terminating signal name, or `None`.
    pub signal: Option<String>,
}

/// A bounded raw tail positioned in whole-stream byte coordinates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OutputSnapshot {
    /// Base64 tail bytes.
    pub tail: String,
    /// Whole-stream total bytes.
    pub total_bytes: u64,
}

/// Spill locations retained on the remote host.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Spills {
    /// Complete stdout spill path, when retained.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdout: Option<RemotePath>,
    /// Complete stderr spill path, when retained.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stderr: Option<RemotePath>,
}

/// Collected snapshots on the final done reply.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Collected {
    /// Final stdout snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdout: Option<OutputSnapshot>,
    /// Final stderr snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stderr: Option<OutputSnapshot>,
}

/// Direct exit, retained output snapshots, and optional complete spill
/// locations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Done {
    /// Direct process exit outcome.
    pub outcome: Outcome,
    /// Remote spill locations.
    pub spills: Spills,
    /// Final collected snapshots.
    pub collected: Collected,
}

/// Remote terminal foreground observation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Foreground {
    /// Foreground process group id.
    pub process_group_id: u32,
    /// Whether input is waiting in the terminal queue.
    pub input_waiting: bool,
}

/// Conservative shell lifecycle observation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalActivity {
    /// `idle`, `busy`, or `unknown`.
    pub state: String,
    /// Monotonic revision.
    pub revision: u64,
}

/// One portable runner-failure rule as carried on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunnerFailureRule {
    /// Exit codes on which the rule may match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_exit_codes: Option<Vec<i32>>,
    /// Non-empty fatal stderr signatures.
    pub fatal_signatures: Vec<String>,
    /// Benign exact stderr lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub informational_lines: Option<Vec<String>>,
}

/// Sandbox confinement facts (dsh sandbox-ssh `factsSchema`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SandboxFacts {
    /// Wrapped argv.
    pub argv: Vec<String>,
    /// Enforcement completeness (`full` / `partial`).
    pub enforcement: String,
    /// Denial dialect signatures.
    pub denial_signatures: Vec<String>,
    /// Structured runner-failure rules.
    pub runner_failure_rules: Vec<RunnerFailureRule>,
}

impl SandboxFacts {
    /// Validates the strict sandbox facts.
    ///
    /// # Errors
    ///
    /// Returns the shape refusal.
    pub fn validate(&self) -> Result<(), String> {
        if self.argv.is_empty() {
            return Err("sandbox facts argv must not be empty".to_owned());
        }
        if !matches!(self.enforcement.as_str(), "full" | "partial") {
            return Err("sandbox enforcement must be full or partial".to_owned());
        }
        if self
            .runner_failure_rules
            .iter()
            .any(|rule| rule.fatal_signatures.is_empty())
        {
            return Err("runnerFailureRules require non-empty fatalSignatures".to_owned());
        }
        Ok(())
    }
}

/// The frame limit for one collected snapshot RPC.
#[must_use]
pub fn output_snapshot_frame_limit(max_bytes: u64) -> usize {
    let bound = max_bytes.saturating_mul(2).saturating_add(1024);
    64 * 1024 * 1024_usize.min(usize::try_from(bound).unwrap_or(usize::MAX))
}
