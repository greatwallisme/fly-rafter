// Rust guideline compliant 2026-12-17
//! Configuration rail and the relative path grammar of the worktree service.
//!
//! The kebab-case keys mirror the dsh `Config` interface (PRD naming
//! adaptation): `directory`, `name-prefix`, `git-command`, `node-command`,
//! `timeout-ms`, `grace-ms`, and `max-output-bytes`. The constructor
//! refusals keep the dsh texts with the key spelling adapted to fr's
//! kebab-case configuration names.

use serde_json::Value;

/// The dsh `namePrefix` default.
pub const DEFAULT_DIRECTORY: &str = ".agents/worktrees";
/// The dsh generated-name prefix default.
pub const DEFAULT_NAME_PREFIX: &str = "dsh-";
/// The dsh executable defaults.
pub const DEFAULT_GIT_COMMAND: &str = "git";
/// The dsh Node executable default (sandboxed directory allocation).
pub const DEFAULT_NODE_COMMAND: &str = "node";
/// The dsh per-command deadline default.
pub const DEFAULT_TIMEOUT_MS: u64 = 60_000;
/// The dsh termination grace default.
pub const DEFAULT_GRACE_MS: u64 = 3_000;
/// The dsh per-stream output cap default.
pub const DEFAULT_MAX_OUTPUT_BYTES: u64 = 65_536;
/// Whether archive cleanup keeps every checkout by default (dsh
/// `retainOnArchive` default false).
pub const DEFAULT_RETAIN_ON_ARCHIVE: bool = false;
/// The largest timer delay Node schedules without clamping (`2^31-1`).
pub const MAX_TIMER_DELAY_MS: u64 = 2_147_483_647;

/// The resolved worktree configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Relative checkout pool inside the source repository.
    pub directory: String,
    /// Prefix for automatically generated branch and checkout names.
    pub name_prefix: String,
    /// Executable name or absolute execution-world path of Git.
    pub git_command: String,
    /// Node executable used for sandboxed directory allocation.
    pub node_command: String,
    /// Deadline in milliseconds for one command.
    pub timeout_ms: u64,
    /// Subprocess termination grace in milliseconds.
    pub grace_ms: u64,
    /// Maximum captured bytes per subprocess output stream.
    pub max_output_bytes: u64,
    /// Keep every checkout when its Session is archived.
    pub retain_on_archive: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            directory: DEFAULT_DIRECTORY.to_owned(),
            name_prefix: DEFAULT_NAME_PREFIX.to_owned(),
            git_command: DEFAULT_GIT_COMMAND.to_owned(),
            node_command: DEFAULT_NODE_COMMAND.to_owned(),
            timeout_ms: DEFAULT_TIMEOUT_MS,
            grace_ms: DEFAULT_GRACE_MS,
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
            retain_on_archive: DEFAULT_RETAIN_ON_ARCHIVE,
        }
    }
}

/// Rejects path traversal independently of Git's branch-name grammar
/// (dsh `relativePath`): non-empty, no backslash or colon, and every
/// slash-separated segment is a non-empty name that is neither `.` nor
/// `..`.
#[must_use]
pub fn relative_path(value: &str) -> bool {
    !value.is_empty()
        && !value.contains('\\')
        && !value.contains(':')
        && value
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

impl Config {
    /// Parses the kebab-case configuration object, applying the dsh
    /// defaults and constructor assertions.
    ///
    /// # Errors
    ///
    /// Returns the verbatim constructor refusal when a field has the
    /// wrong type, a path is not relative, an executable is blank, or a
    /// numeric bound is violated.
    pub fn parse(value: &Value) -> Result<Self, String> {
        let object = match value {
            Value::Null => None,
            Value::Object(map) => Some(map),
            _ => return Err("worktree: config must be an object".to_owned()),
        };
        let string = |key: &str, default: &str| -> Result<String, String> {
            let Some(raw) = object.and_then(|map| map.get(key)) else {
                return Ok(default.to_owned());
            };
            if raw.is_null() {
                return Ok(default.to_owned());
            }
            raw.as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("worktree: {key} must be a string"))
        };
        let number = |key: &str, default: u64| -> Result<u64, String> {
            let Some(raw) = object.and_then(|map| map.get(key)) else {
                return Ok(default);
            };
            if raw.is_null() {
                return Ok(default);
            }
            let invalid = || {
                format!(
                    "worktree: {key} must be a positive integer no greater than {MAX_TIMER_DELAY_MS}"
                )
            };
            let Some(value) = raw.as_f64() else {
                return Err(invalid());
            };
            if !value.is_finite() || value.fract() != 0.0 || value < 1.0 || value > 2_147_483_647.0
            {
                return Err(invalid());
            }
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "the range is checked as a positive integral f64 bounded by 2^31-1"
            )]
            Ok(value as u64)
        };

        let boolean = |key: &str, default: bool| -> Result<bool, String> {
            let Some(raw) = object.and_then(|map| map.get(key)) else {
                return Ok(default);
            };
            if raw.is_null() {
                return Ok(default);
            }
            raw.as_bool()
                .ok_or_else(|| format!("worktree: {key} must be a boolean"))
        };
        let config = Self {
            directory: string("directory", DEFAULT_DIRECTORY)?,
            name_prefix: string("name-prefix", DEFAULT_NAME_PREFIX)?,
            git_command: string("git-command", DEFAULT_GIT_COMMAND)?,
            node_command: string("node-command", DEFAULT_NODE_COMMAND)?,
            timeout_ms: number("timeout-ms", DEFAULT_TIMEOUT_MS)?,
            grace_ms: number("grace-ms", DEFAULT_GRACE_MS)?,
            max_output_bytes: number("max-output-bytes", DEFAULT_MAX_OUTPUT_BYTES)?,
            retain_on_archive: boolean("retain-on-archive", DEFAULT_RETAIN_ON_ARCHIVE)?,
        };
        if !relative_path(&config.directory) {
            return Err(
                "worktree: directory must be a relative directory without dot segments".to_owned(),
            );
        }
        if !relative_path(&format!("{}name", config.name_prefix))
            || config.name_prefix.starts_with('-')
        {
            return Err("worktree: name-prefix must produce a relative branch name".to_owned());
        }
        if config.git_command.trim().is_empty() {
            return Err("worktree: git-command must not be empty".to_owned());
        }
        if config.node_command.trim().is_empty() {
            return Err("worktree: node-command must not be empty".to_owned());
        }
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The empty row resolves to every dsh default.
    #[test]
    fn defaults_match_the_dsh_config() {
        assert_eq!(
            Config::parse(&json!({})).expect("defaults"),
            Config::default()
        );
        assert_eq!(
            Config::parse(&Value::Null).expect("null defaults"),
            Config::default()
        );
        let config = Config::default();
        assert_eq!(config.directory, ".agents/worktrees");
        assert_eq!(config.name_prefix, "dsh-");
        assert_eq!(config.git_command, "git");
        assert_eq!(config.node_command, "node");
        assert_eq!(config.timeout_ms, 60_000);
        assert_eq!(config.grace_ms, 3_000);
        assert_eq!(config.max_output_bytes, 65_536);
    }

    /// The relative path grammar matches the dsh `relativePath` predicate.
    #[test]
    fn relative_path_rejects_traversal_and_empty_segments() {
        for valid in ["topic", "topic/nested", "a.b", ".agents/worktrees"] {
            assert!(relative_path(valid), "{valid} is relative");
        }
        for invalid in [
            "", ".", "..", "a/../b", "a/./b", "a//b", "/abs", "a\\b", "a:b", "dir/",
        ] {
            assert!(!relative_path(invalid), "{invalid} is rejected");
        }
    }

    /// The constructor assertions pin the dsh refusal texts.
    #[test]
    fn constructor_refusals_pin_the_texts() {
        assert_eq!(
            Config::parse(&json!({"directory": "../pool"})).expect_err("dot segments reject"),
            "worktree: directory must be a relative directory without dot segments"
        );
        assert_eq!(
            Config::parse(&json!({"name-prefix": "-bad"})).expect_err("leading dash rejects"),
            "worktree: name-prefix must produce a relative branch name"
        );
        assert_eq!(
            Config::parse(&json!({"git-command": "  "})).expect_err("blank git rejects"),
            "worktree: git-command must not be empty"
        );
        assert_eq!(
            Config::parse(&json!({"node-command": ""})).expect_err("blank node rejects"),
            "worktree: node-command must not be empty"
        );
        for key in ["timeout-ms", "grace-ms", "max-output-bytes"] {
            for bad in [
                json!(0),
                json!(-1),
                json!(1.5),
                json!(MAX_TIMER_DELAY_MS + 1),
            ] {
                let error = Config::parse(&json!({ key: bad })).expect_err("bad bound rejects");
                assert_eq!(
                    error,
                    format!(
                        "worktree: {key} must be a positive integer no greater than {MAX_TIMER_DELAY_MS}"
                    )
                );
            }
        }
    }

    /// The configured values overwrite the defaults.
    #[test]
    fn configured_values_override_the_defaults() {
        let config = Config::parse(&json!({
            "directory": "checkouts",
            "name-prefix": "task-",
            "git-command": "/usr/bin/git",
            "node-command": "/usr/bin/node",
            "timeout-ms": 100,
            "grace-ms": 200,
            "max-output-bytes": 300,
        }))
        .expect("valid config");
        assert_eq!(config.directory, "checkouts");
        assert_eq!(config.name_prefix, "task-");
        assert_eq!(config.git_command, "/usr/bin/git");
        assert_eq!(config.node_command, "/usr/bin/node");
        assert_eq!(config.timeout_ms, 100);
        assert_eq!(config.grace_ms, 200);
        assert_eq!(config.max_output_bytes, 300);
    }
}
