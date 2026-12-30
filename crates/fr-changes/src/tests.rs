//! Tests for the workspace-changes domain config.

use super::*;

#[test]
fn default_timeout_is_three_seconds() {
    let config = ChangesConfig::default();
    assert_eq!(config.timeout_ms, 3_000);
    assert_eq!(DEFAULT_TIMEOUT_MS, 3_000);
}
