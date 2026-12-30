// Rust guideline compliant 2026-12-30
//! Tests for the canonical ISO-8601 instant.
use super::canonical_instant;

#[test]
fn the_instant_matches_the_dsh_isoscope() {
    assert_eq!(
        canonical_instant(1_795_651_200_000),
        "2026-11-26T00:00:00.000Z"
    );
    assert_eq!(canonical_instant(0), "1970-01-01T00:00:00.000Z");
    assert_eq!(canonical_instant(1), "1970-01-01T00:00:00.001Z");
    assert_eq!(canonical_instant(-1), "1969-12-31T23:59:59.999Z");
}
