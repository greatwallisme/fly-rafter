//! ACP MCP-server declaration validation and translation into the
//! runtime mount rows (dsh `acp/src/mcp.ts` verbatim rules).
//!
//! Validation runs before the agent is created ("validate, then
//! publish"): normalized names are unique, stdio commands are absolute,
//! environment entries are legal and unique, HTTP URLs are absolute
//! `http(s)`, and header names/values pass the RFC 7230 token rules with
//! case-insensitive uniqueness. Every other transport is refused.

use fr_wire::acp::McpServerDeclaration;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

/// The valid composed server-name alphabet (`[A-Za-z0-9_-]{1,32}`).
fn valid_server_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (1..=32).contains(&bytes.len())
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_' || *byte == b'-')
}

/// Whether the text carries a control character (U+0000-U+001F, U+007F).
fn has_control(text: &str) -> bool {
    text.chars().any(char::is_control)
}

/// Produces the stable tool namespace for one ACP server name.
///
/// # Errors
///
/// Refuses blank or control-character names.
pub fn normalize_server_name(name: &str) -> Result<String, String> {
    if name.trim().is_empty() || has_control(name) {
        return Err("mcpServers contains an invalid server name".to_owned());
    }
    if valid_server_name(name) {
        return Ok(name.to_owned());
    }
    let mut slug = String::with_capacity(20);
    let mut pending_separator = false;
    for ch in name.nfkd() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            if pending_separator && !slug.is_empty() {
                slug.push('_');
            }
            pending_separator = false;
            slug.push(ch);
        } else {
            pending_separator = true;
        }
    }
    let trimmed = slug.trim_matches('_').to_owned();
    let slug: String = if trimmed.is_empty() {
        "server".to_owned()
    } else {
        trimmed.chars().take(20).collect()
    };
    let digest = Sha256::digest(name.as_bytes());
    let hex = format!("{digest:x}");
    let head: String = format!("{slug}_{}", &hex[..8]);
    Ok(head.chars().take(32).collect())
}

/// One ordered name/value entry converted into a map with duplicate
/// refusal.
fn entries_to_record(
    entries: &[fr_wire::acp::NameValue],
    field: &str,
    kind: EntryKind,
) -> Result<Vec<(String, String)>, String> {
    let mut names: Vec<String> = Vec::with_capacity(entries.len());
    let mut pairs = Vec::with_capacity(entries.len());
    for entry in entries {
        match kind {
            EntryKind::Environment => {
                if entry.name.is_empty()
                    || entry.name.contains('=')
                    || entry.name.contains('\0')
                    || entry.value.contains('\0')
                {
                    return Err(format!("{field} contains an invalid environment entry"));
                }
            }
            EntryKind::Header => {
                if !valid_header_name(&entry.name) || !valid_header_value(&entry.value) {
                    return Err(format!("{field} contains an invalid header entry"));
                }
            }
        }
        let identity = match kind {
            EntryKind::Environment => entry.name.clone(),
            EntryKind::Header => entry.name.to_ascii_lowercase(),
        };
        if names.contains(&identity) {
            return Err(format!("{field} contains duplicate name: {}", entry.name));
        }
        names.push(identity);
        pairs.push((entry.name.clone(), entry.value.clone()));
    }
    Ok(pairs)
}

/// Which ordered entry list is being validated.
#[derive(Clone, Copy)]
enum EntryKind {
    /// Environment variables (case-sensitive names).
    Environment,
    /// HTTP headers (case-insensitive names).
    Header,
}

/// The RFC 7230 token rule Node's `validateHeaderName` applies.
fn valid_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

/// Node's `validateHeaderValue` character rule: printable text plus tab.
fn valid_header_value(value: &str) -> bool {
    value
        .chars()
        .all(|ch| ch == '\t' || (!ch.is_control() && ch != '\u{7f}'))
}

/// Requires an absolute `http(s)` URL (the dsh `new URL` + protocol
/// check).
fn valid_http_url(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    let rest = if let Some(rest) = lower.strip_prefix("https://") {
        rest
    } else if let Some(rest) = lower.strip_prefix("http://") {
        rest
    } else {
        return false;
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    !authority.is_empty()
        && !authority
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
}

/// Validates one session's complete declaration list and returns the
/// mount rows in declaration order.
///
/// # Errors
///
/// Returns the first declaration refusal with the dsh message text.
pub fn resolve_servers(
    declarations: &[McpServerDeclaration],
    session_cwd: &str,
) -> Result<Vec<Value>, String> {
    let mut names: Vec<String> = Vec::with_capacity(declarations.len());
    let mut rows = Vec::with_capacity(declarations.len());
    for (index, server) in declarations.iter().enumerate() {
        let name = normalize_server_name(&server.name)?;
        if names.contains(&name) {
            return Err(format!(
                "mcpServers contains duplicate normalized name: {name}"
            ));
        }
        names.push(name.clone());
        match server.transport.as_deref() {
            None => {
                let command = server.command.as_deref().unwrap_or_default();
                if !std::path::Path::new(command).is_absolute() {
                    return Err(format!(
                        "mcpServers[{index}].command must be an absolute path"
                    ));
                }
                let env = entries_to_record(
                    &server.env,
                    &format!("mcpServers[{index}].env"),
                    EntryKind::Environment,
                )?;
                let env: serde_json::Map<String, Value> = env
                    .into_iter()
                    .map(|(key, value)| (key, Value::String(value)))
                    .collect();
                rows.push(json!({
                    "transport": "stdio",
                    "server-name": name,
                    "command": command,
                    "args": server.args,
                    "env": env,
                    "cwd": session_cwd,
                    "fail-on-startup-error": true,
                }));
            }
            Some("http") => {
                let url = server.url.as_deref().unwrap_or_default();
                if !valid_http_url(url) {
                    return Err(format!(
                        "mcpServers[{index}].url must be an absolute HTTP(S) URL"
                    ));
                }
                let headers = entries_to_record(
                    &server.headers,
                    &format!("mcpServers[{index}].headers"),
                    EntryKind::Header,
                )?;
                let headers: serde_json::Map<String, Value> = headers
                    .into_iter()
                    .map(|(key, value)| (key, Value::String(value)))
                    .collect();
                rows.push(json!({
                    "transport": "streamable-http",
                    "server-name": name,
                    "url": url,
                    "headers": headers,
                    "fail-on-startup-error": true,
                }));
            }
            Some(other) => {
                return Err(format!(
                    "mcpServers[{index}] transport {other} is not supported"
                ));
            }
        }
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::{normalize_server_name, resolve_servers};
    use fr_wire::acp::McpServerDeclaration;
    use serde_json::json;

    fn declaration(value: serde_json::Value) -> McpServerDeclaration {
        serde_json::from_value(value).expect("declaration")
    }

    #[test]
    fn valid_names_pass_through_verbatim() {
        assert_eq!(normalize_server_name("local-1").expect("name"), "local-1");
    }

    #[test]
    fn invalid_names_slug_with_a_digest_suffix() {
        let name = normalize_server_name("My Server!").expect("name");
        assert!(name.starts_with("My_Server_"), "{name}");
        assert_eq!(name.len(), 18);
        assert!(
            name.chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        );
        let accented = normalize_server_name("café").expect("name");
        assert!(accented.starts_with("cafe_"), "{accented}");
    }

    #[test]
    fn blank_and_control_names_are_refused() {
        for name in ["", "   ", "bad\u{0}name", "bad\nname"] {
            let error = normalize_server_name(name).expect_err("refused name");
            assert!(error.contains("invalid server name"), "{error}");
        }
    }

    #[test]
    fn stdio_rows_carry_the_mount_contract() {
        let rows = resolve_servers(
            &[declaration(json!({
                "name": "local",
                "command": "/bin/server",
                "args": ["--x"],
                "env": [{"name": "A", "value": "B"}]
            }))],
            "/work",
        )
        .expect("rows");
        assert_eq!(
            rows[0],
            json!({
                "transport": "stdio",
                "server-name": "local",
                "command": "/bin/server",
                "args": ["--x"],
                "env": {"A": "B"},
                "cwd": "/work",
                "fail-on-startup-error": true
            })
        );
    }

    #[test]
    fn http_rows_carry_url_and_headers() {
        let rows = resolve_servers(
            &[declaration(json!({
                "type": "http",
                "name": "remote",
                "url": "https://example.test/mcp",
                "headers": [{"name": "X-Key", "value": "v"}]
            }))],
            "/work",
        )
        .expect("rows");
        assert_eq!(rows[0]["transport"], "streamable-http");
        assert_eq!(rows[0]["url"], "https://example.test/mcp");
        assert_eq!(rows[0]["headers"], json!({"X-Key": "v"}));
    }

    #[test]
    fn relative_commands_and_bad_urls_are_refused() {
        let error = resolve_servers(
            &[declaration(json!({"name": "x", "command": "server"}))],
            "/work",
        )
        .expect_err("relative command");
        assert!(error.contains("must be an absolute path"), "{error}");
        let error = resolve_servers(
            &[declaration(
                json!({"type": "http", "name": "x", "url": "ftp://example.test"}),
            )],
            "/work",
        )
        .expect_err("bad scheme");
        assert!(error.contains("absolute HTTP(S) URL"), "{error}");
    }

    #[test]
    fn duplicate_names_and_bad_entries_are_refused() {
        let error = resolve_servers(
            &[
                declaration(json!({"name": "My Server", "command": "/bin/x"})),
                declaration(json!({"name": "My Server", "command": "/bin/y"})),
            ],
            "/work",
        )
        .expect_err("normalized duplicate");
        assert!(error.contains("duplicate normalized name"), "{error}");
        let error = resolve_servers(
            &[declaration(json!({
                "name": "x",
                "command": "/bin/x",
                "env": [{"name": "A=B", "value": "v"}]
            }))],
            "/work",
        )
        .expect_err("bad env");
        assert!(error.contains("invalid environment entry"), "{error}");
        let error = resolve_servers(
            &[declaration(json!({
                "type": "http",
                "name": "x",
                "url": "https://example.test",
                "headers": [{"name": "X-K", "value": "a"}, {"name": "x-k", "value": "b"}]
            }))],
            "/work",
        )
        .expect_err("duplicate header");
        assert!(error.contains("duplicate name"), "{error}");
    }

    #[test]
    fn other_transports_are_refused() {
        let error = resolve_servers(
            &[declaration(
                json!({"type": "sse", "name": "x", "url": "https://example.test"}),
            )],
            "/work",
        )
        .expect_err("sse");
        assert!(error.contains("transport sse is not supported"), "{error}");
    }
}
