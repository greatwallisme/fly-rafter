//! The one definition of a well-formed provider API key, shared by every
//! adapter that puts one in an HTTP header (dsh `dsh-llm/api-key.ts`).

use crate::js_string::trim_ecmascript;

/// Why a supplied API key cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiKeyRejection {
    /// The trimmed key was empty.
    Empty,
    /// The key carries characters no HTTP header can carry.
    IllegalCharacters,
}

/// Judge one *supplied* API key, trimming surrounding whitespace first.
///
/// Trimming is silent because a padded key has one unambiguous reading;
/// every other defect is reported. The trim is the ECMAScript one the
/// reference applies (`String.prototype.trim`), which strips U+FEFF — a
/// zero-width character a copied key often carries invisibly — while Rust's
/// `str::trim` keeps it and the printable-ASCII gate would then reject a key
/// that looks perfect to the user. Absence is a configuration state this
/// function never sees — a profile naming no credential authenticates
/// through the provider's own ambient discovery — so callers decide whether
/// a value was supplied before asking (dsh `normalizeApiKey`).
///
/// # Errors
/// [`ApiKeyRejection::Empty`] for a blank key, [`ApiKeyRejection::IllegalCharacters`]
/// for characters outside the printable-ASCII header set.
pub fn normalize_api_key(raw: &str) -> Result<String, ApiKeyRejection> {
    let value = trim_ecmascript(raw);
    if value.is_empty() {
        return Err(ApiKeyRejection::Empty);
    }
    let legal = value
        .chars()
        .all(|character| ('\x21'..='\x7E').contains(&character));
    if !legal {
        return Err(ApiKeyRejection::IllegalCharacters);
    }
    Ok(value.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_api_key_trims_and_rejects() {
        // A padded legal key trims silently to its unambiguous reading.
        assert_eq!(
            normalize_api_key("  sk-abc123  ").expect("padded legal key"),
            "sk-abc123"
        );
        // Whitespace-only is empty after the silent trim.
        assert_eq!(
            normalize_api_key("   ").expect_err("blank key"),
            ApiKeyRejection::Empty
        );
        // A non-ASCII character cannot ride an HTTP header verbatim.
        assert_eq!(
            normalize_api_key("sk-abc\u{00e9}def").expect_err("Latin-1 key"),
            ApiKeyRejection::IllegalCharacters
        );
    }

    /// A key pasted from a web page often carries an invisible U+FEFF on
    /// either end. The reference trims it; Rust's own `trim` keeps it and
    /// the printable-ASCII gate then rejects a key that looks perfect.
    #[test]
    fn normalize_api_key_strips_the_zero_width_pad() {
        assert_eq!(
            normalize_api_key("\u{FEFF}sk-abc123").expect("leading ZWNBSP"),
            "sk-abc123"
        );
        assert_eq!(
            normalize_api_key("sk-abc123\u{FEFF}").expect("trailing ZWNBSP"),
            "sk-abc123"
        );
        assert_eq!(
            normalize_api_key("\u{FEFF}\u{FEFF}sk-abc123\u{FEFF}\u{FEFF}")
                .expect("repeated ZWNBSP on both ends"),
            "sk-abc123"
        );
        // A ZWNBSP-only key is empty once trimmed, not illegal.
        assert_eq!(
            normalize_api_key("\u{FEFF}").expect_err("empty after the trim"),
            ApiKeyRejection::Empty
        );
        // The ECMAScript set is not "all Unicode whitespace": U+0085 is not in
        // it, so it survives the trim and stays illegal.
        assert_eq!(
            normalize_api_key("\u{0085}sk-abc123").expect_err("NEL is not trimmed"),
            ApiKeyRejection::IllegalCharacters
        );
    }
}
