// Rust guideline compliant 2026-11-07
//! The public tool-name bridge (dsh `tools.ts:81-87` 1:1): the
//! model-facing name of one MCP tool is `mcp__<server>__<raw>`
//! normalized to the DeepSeek function-name contract (64 characters,
//! `[A-Za-z0-9_-]`); a lossy normalization appends the 12-hex-char
//! SHA-256 identity digest so distinct MCP identities never collapse
//! into one public name.

use sha2::Digest as _;

/// The DeepSeek function-name ceiling (wire protocol constant).
const MAX_PUBLIC_NAME_LENGTH: usize = 64;
/// The hex digest length appended on lossy normalization.
const HASH_LENGTH: usize = 12;

/// Derives the model-facing public name for one MCP tool identity.
///
/// The clean case is the verbatim join; character replacement or
/// truncation changes the name, so the identity hash is appended (the
/// raw name is only ever sent on the wire `tools/call`, never parsed
/// back out of the public name).
#[must_use]
pub fn public_tool_name(server_name: &str, raw_name: &str) -> String {
    let joined = format!("mcp__{server_name}__{raw_name}");
    let normalized: String = joined
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if normalized == joined && normalized.len() <= MAX_PUBLIC_NAME_LENGTH {
        return normalized;
    }
    let mut digest = sha2::Sha256::new();
    digest.update(server_name.as_bytes());
    digest.update([0]);
    digest.update(raw_name.as_bytes());
    let hex = format!("{:x}", digest.finalize());
    let hash = &hex[..HASH_LENGTH];
    let keep = MAX_PUBLIC_NAME_LENGTH - HASH_LENGTH - 1;
    format!("{}_{hash}", &normalized[..normalized.floor_char_boundary(keep)])
}

/// The char-boundary floor helper (stable Rust has no
/// `floor_char_boundary` outside nightly; ASCII names dominate the
/// contract, and a multi-byte boundary falls back to the prior ASCII
/// boundary without changing the name's validity).
trait FloorCharBoundary {
    /// The largest index at or below `index` that sits on a char
    /// boundary.
    fn floor_char_boundary(&self, index: usize) -> usize;
}

impl FloorCharBoundary for str {
    fn floor_char_boundary(&self, index: usize) -> usize {
        if index >= self.len() {
            return self.len();
        }
        let mut boundary = index;
        while !self.is_char_boundary(boundary) {
            boundary = boundary.saturating_sub(1);
        }
        boundary
    }
}

#[cfg(test)]
mod tests {
    use super::public_tool_name;

    #[test]
    fn clean_names_join_verbatim() {
        assert_eq!(public_tool_name("server-a", "raw-tool"), "mcp__server-a__raw-tool");
        assert_eq!(public_tool_name("srv", "taken"), "mcp__srv__taken");
    }

    #[test]
    fn lossy_names_normalize_with_hash() {
        let name = public_tool_name("server a", "raw.tool");
        assert!(name.starts_with("mcp__server_a__raw_tool_"));
        assert_eq!(name.len(), 64);
        assert!(name.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'));
    }

    #[test]
    fn long_names_truncate_with_hash() {
        let raw = "a".repeat(80);
        let name = public_tool_name("server-a", &raw);
        assert_eq!(name.len(), 64);
        assert!(name.ends_with(&public_tool_name("server-a", &raw)[53..64]));
        // Distinct long identities keep distinct suffixes.
        let other = public_tool_name("server-a", &format!("{raw}b"));
        assert_ne!(name, other);
    }

    #[test]
    fn identities_stay_distinct_under_collision_pressure() {
        let a = public_tool_name("srv", &"x".repeat(70));
        let b = public_tool_name("srv", &"x".repeat(69) + "y");
        assert_ne!(a, b);
        let c = public_tool_name("server-a", "tool");
        let d = public_tool_name("server-a!", "tool");
        assert_ne!(c, d);
    }

    #[test]
    fn hash_is_the_twelve_hex_identity_digest() {
        // The identity digest pins `sha256("srv\0tool")[:12]`.
        let expected = {
            use sha2::Digest as _;
            let mut digest = sha2::Sha256::new();
            digest.update(b"srv");
            digest.update([0]);
            digest.update(b"tool");
            format!("{:x}", digest.finalize())[..12].to_owned()
        };
        let name = public_tool_name("srv", "tool!");
        assert!(name.contains(&format!("_{expected}")));
    }
}
