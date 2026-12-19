// Rust guideline compliant 2026-12-19
//! Deployment configuration for the SSH connection (dsh
//! `packages/ssh/ssh/src/index.ts` Config 1:1, keys kebab-case).

use serde_json::Value;

/// Installed helper invocation; script deployments may also install a PTC
/// bootstrap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelperLaunch {
    /// Run the installed script with a separately installed executable.
    NodeScript {
        /// Absolute remote Node executable.
        node: String,
        /// Absolute remote PTC bootstrap; paired with `bootstrap_hash`.
        bootstrap_path: Option<String>,
        /// Lowercase SHA-256 of `bootstrap_path`.
        bootstrap_hash: Option<String>,
    },
    /// Run the helper executable with its embedded runtime.
    Executable,
}

impl HelperLaunch {
    /// The launch-kind wire word (`node-script` / `executable`).
    #[must_use]
    pub const fn kind_word(&self) -> &'static str {
        match self {
            Self::NodeScript { .. } => "node-script",
            Self::Executable => "executable",
        }
    }
}

/// Deployment-owned SSH identity and installed helper; no model argument
/// selects these values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// OpenSSH host alias, including its existing user, key and known-host
    /// configuration.
    pub host: String,
    /// Explicit script or self-contained executable invocation.
    pub launch: HelperLaunch,
    /// Absolute path to the installed, bundled helper entry.
    pub helper: String,
    /// Lowercase SHA-256 of that bundled helper; mismatches refuse the
    /// connection.
    pub helper_hash: String,
    /// Absolute remote default workspace.
    pub workspace: String,
    /// Connection and administrative-request deadline.
    pub request_timeout_ms: u64,
    /// Maximum JSON payload bytes per helper request or response.
    pub max_frame_bytes: u64,
    /// Maximum ordinary requests; heartbeat and bounded cleanup reserve
    /// capacity.
    pub max_pending: u64,
    /// Remote helper lease; loss of heartbeats starts remote cleanup.
    pub lease_ms: u64,
}

/// The default connection and administrative-request deadline in
/// milliseconds.
pub const DEFAULT_REQUEST_TIMEOUT_MS: u64 = 30_000;
/// The default per-message JSON payload ceiling (64 MiB).
pub const DEFAULT_MAX_FRAME_BYTES: u64 = 64 * 1024 * 1024;
/// The default ordinary outstanding-request ceiling.
pub const DEFAULT_MAX_PENDING: u64 = 128;
/// The default helper heartbeat lease in milliseconds.
pub const DEFAULT_LEASE_MS: u64 = 30_000;

/// Lowercase SHA-256 hex validator (64 characters).
#[must_use]
pub fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Validates the OpenSSH alias grammar before any process starts.
fn validate_host(host: &str) -> Result<(), String> {
    let mut bytes = host.bytes();
    let Some(first) = bytes.next() else {
        return Err("SSH host alias must not be empty".to_owned());
    };
    if !(first.is_ascii_alphanumeric()) {
        return Err("SSH host alias has an invalid first character".to_owned());
    }
    if !bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'@' | b'-'))
    {
        return Err("SSH host alias contains an invalid character".to_owned());
    }
    Ok(())
}

/// Requires an absolute remote POSIX path.
fn absolute_path(value: &Value, key: &str) -> Result<String, String> {
    let Some(text) = value.as_str() else {
        return Err(format!("{key} must be a string"));
    };
    if !text.starts_with('/') || text.contains('\0') {
        return Err(format!("{key} must be an absolute POSIX path"));
    }
    Ok(text.to_owned())
}

/// Reads one positive integer bound.
fn bounded_integer(
    object: &serde_json::Map<String, Value>,
    key: &str,
    default: Option<u64>,
    min: u64,
    max: u64,
) -> Result<u64, String> {
    match object.get(key) {
        None => default.ok_or_else(|| format!("{key} is required")),
        Some(Value::Number(number)) => {
            let Some(value) = number.as_u64() else {
                return Err(format!("{key} must be a positive integer"));
            };
            if value < min || value > max {
                return Err(format!("{key} must be between {min} and {max}"));
            }
            Ok(value)
        }
        Some(_) => Err(format!("{key} must be a positive integer")),
    }
}

/// Parses the helper launch union strictly.
fn parse_launch(value: &Value) -> Result<HelperLaunch, String> {
    let Some(object) = value.as_object() else {
        return Err("launch must be an object".to_owned());
    };
    let Some(Value::String(kind)) = object.get("kind") else {
        return Err("launch.kind must be a string".to_owned());
    };
    match kind.as_str() {
        "node-script" => {
            for key in object.keys() {
                if !matches!(
                    key.as_str(),
                    "kind" | "node" | "bootstrap-path" | "bootstrap-hash"
                ) {
                    return Err(format!("launch has an unrecognized key `{key}`"));
                }
            }
            let node = object
                .get("node")
                .ok_or_else(|| "launch.node is required".to_owned())?;
            let node = absolute_path(node, "launch.node")?;
            let bootstrap_path = object
                .get("bootstrap-path")
                .filter(|value| !value.is_null())
                .map(|value| absolute_path(value, "launch.bootstrap-path"))
                .transpose()?;
            let bootstrap_hash = object
                .get("bootstrap-hash")
                .filter(|value| !value.is_null())
                .map(|value| {
                    let Some(text) = value.as_str() else {
                        return Err("launch.bootstrap-hash must be a string".to_owned());
                    };
                    if !is_sha256_hex(text) {
                        return Err(
                            "launch.bootstrap-hash must be a lowercase SHA-256 hex digest"
                                .to_owned(),
                        );
                    }
                    Ok(text.to_owned())
                })
                .transpose()?;
            if bootstrap_path.is_some() != bootstrap_hash.is_some() {
                return Err("bootstrapPath and bootstrapHash must be paired".to_owned());
            }
            Ok(HelperLaunch::NodeScript {
                node,
                bootstrap_path,
                bootstrap_hash,
            })
        }
        "executable" => {
            for key in object.keys() {
                if key != "kind" {
                    return Err(format!("launch has an unrecognized key `{key}`"));
                }
            }
            Ok(HelperLaunch::Executable)
        }
        other => Err(format!("launch.kind `{other}` is not recognized")),
    }
}

impl Config {
    /// Parses and validates one deployment config document.
    ///
    /// # Errors
    ///
    /// Returns the validation message before any SSH process is spawned.
    pub fn parse(value: &Value) -> Result<Self, String> {
        let Some(object) = value.as_object() else {
            return Err("SSH config must be an object".to_owned());
        };
        for key in object.keys() {
            if !matches!(
                key.as_str(),
                "host"
                    | "launch"
                    | "helper"
                    | "helper-hash"
                    | "workspace"
                    | "request-timeout-ms"
                    | "max-frame-bytes"
                    | "max-pending"
                    | "lease-ms"
            ) {
                return Err(format!("SSH config has an unrecognized key `{key}`"));
            }
        }
        let Some(host) = object.get("host").and_then(Value::as_str) else {
            return Err("host is required and must be a string".to_owned());
        };
        validate_host(host)?;
        let launch = parse_launch(
            object
                .get("launch")
                .ok_or_else(|| "launch is required".to_owned())?,
        )?;
        let helper = absolute_path(
            object
                .get("helper")
                .ok_or_else(|| "helper is required".to_owned())?,
            "helper",
        )?;
        let helper_hash = match object.get("helper-hash").and_then(Value::as_str) {
            Some(text) if is_sha256_hex(text) => text.to_owned(),
            Some(_) => {
                return Err("helper-hash must be a lowercase SHA-256 hex digest".to_owned());
            }
            None => return Err("helper-hash is required and must be a string".to_owned()),
        };
        let workspace = absolute_path(
            object
                .get("workspace")
                .ok_or_else(|| "workspace is required".to_owned())?,
            "workspace",
        )?;
        let request_timeout_ms = bounded_integer(
            object,
            "request-timeout-ms",
            Some(DEFAULT_REQUEST_TIMEOUT_MS),
            1,
            2_147_483_647,
        )?;
        let max_frame_bytes = bounded_integer(
            object,
            "max-frame-bytes",
            Some(DEFAULT_MAX_FRAME_BYTES),
            1,
            64 * 1024 * 1024,
        )?;
        let max_pending =
            bounded_integer(object, "max-pending", Some(DEFAULT_MAX_PENDING), 1, 128)?;
        let lease_ms = bounded_integer(object, "lease-ms", Some(DEFAULT_LEASE_MS), 3_000, 600_000)?;
        Ok(Self {
            host: host.to_owned(),
            launch,
            helper,
            helper_hash,
            workspace,
            request_timeout_ms,
            max_frame_bytes,
            max_pending,
            lease_ms,
        })
    }

    /// The client platform gate (`linux` / `darwin` only).
    ///
    /// # Errors
    ///
    /// Returns the POSIX client refusal on unsupported hosts.
    pub fn ensure_posix_client() -> Result<(), String> {
        if cfg!(any(target_os = "linux", target_os = "macos")) {
            Ok(())
        } else {
            Err("SSH runtime requires a POSIX client".to_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn valid() -> Value {
        json!({
            "host": "dev@build-01",
            "launch": { "kind": "executable" },
            "helper": "/opt/fr/fr-ssh-helper",
            "helper-hash": "a".repeat(64),
            "workspace": "/srv/work",
        })
    }

    #[test]
    fn config_defaults_parse_and_validate_bounds() {
        let config = Config::parse(&valid()).expect("minimal config");
        assert_eq!(config.request_timeout_ms, 30_000);
        assert_eq!(config.max_frame_bytes, 64 * 1024 * 1024);
        assert_eq!(config.max_pending, 128);
        assert_eq!(config.lease_ms, 30_000);
        for (key, value) in [
            ("host", json!("-option")),
            ("host", json!("alias; command")),
            ("host", json!("alias name")),
            ("helper-hash", json!("A".repeat(64))),
            ("helper-hash", json!("abc")),
            ("helper", json!("relative/helper")),
            ("workspace", json!("relative/workspace")),
            ("request-timeout-ms", json!(0)),
            ("request-timeout-ms", json!(2_147_483_648_u64)),
            ("max-frame-bytes", json!(64 * 1024 * 1024 + 1)),
            ("max-pending", json!(129)),
            ("lease-ms", json!(2_999)),
        ] {
            let mut bad = valid();
            bad[key] = value;
            assert!(
                Config::parse(&bad).is_err(),
                "{key} must refuse the invalid value"
            );
        }
    }

    #[test]
    fn node_script_launch_requires_paired_bootstrap_identity() {
        let mut config = valid();
        config["launch"] = json!({
            "kind": "node-script",
            "node": "/opt/node/bin/node",
            "bootstrap-path": "/opt/fr/bootstrap.js",
        });
        assert!(
            Config::parse(&config)
                .expect_err("bootstrap path without hash refuses")
                .contains("paired")
        );
        config["launch"]["bootstrap-hash"] = json!("b".repeat(64));
        let parsed = Config::parse(&config).expect("paired bootstrap");
        assert!(matches!(
            parsed.launch,
            HelperLaunch::NodeScript {
                bootstrap_path: Some(_),
                bootstrap_hash: Some(_),
                ..
            }
        ));
        config["launch"]["node"] = json!("node");
        assert!(Config::parse(&config).is_err(), "relative node refuses");
        config["launch"] = json!({ "kind": "executable", "extra": true });
        assert!(
            Config::parse(&config).is_err(),
            "unknown launch key refuses"
        );
    }

    #[test]
    fn launch_command_and_ssh_args_quote_remote_artifacts() {
        let mut config = Config::parse(&valid()).expect("valid config");
        config.launch = HelperLaunch::NodeScript {
            node: "/remote/node".to_owned(),
            bootstrap_path: None,
            bootstrap_hash: None,
        };
        config.helper = "/remote/helper's file.js".to_owned();
        let launch = crate::connection::launch_command(&config);
        assert_eq!(
            launch,
            "'/remote/node' '--disable-sigusr1' '/remote/helper'\\''s file.js'"
        );
        let args = crate::connection::ssh_master_args(&config, "/tmp/control");
        for required in [
            "BatchMode=yes",
            "StrictHostKeyChecking=yes",
            "ForwardAgent=no",
            "ClearAllForwardings=yes",
        ] {
            assert!(args.iter().any(|arg| arg == required), "missing {required}");
        }
        assert_eq!(args.last().map(String::as_str), Some(launch.as_str()));
    }
}
