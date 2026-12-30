// Rust guideline compliant 2026-12-30
use super::*;

#[test]
fn warmup_pause_scales_with_the_slice_and_respects_the_bounds() {
    assert_eq!(
        warmup_pause_ms(Duration::from_millis(10), 5, 3.0, 2_000),
        30,
        "a short slice scales by the cooldown multiplier"
    );
    assert_eq!(
        warmup_pause_ms(Duration::from_millis(1_000), 5, 3.0, 2_000),
        2_000,
        "the pause caps at max-warmup-pause-ms"
    );
    assert_eq!(
        warmup_pause_ms(Duration::ZERO, 5, 3.0, 2_000),
        5,
        "the background pause is the floor"
    );
    assert_eq!(
        warmup_pause_ms(Duration::from_millis(100), 5, 0.0, 2_000),
        5,
        "a zero multiplier uses the floor"
    );
    assert_eq!(
        warmup_pause_ms(Duration::from_millis(10), 5, 0.333, 2_000),
        5,
        "a sub-floor scaled pause clamps up to the background pause"
    );
    assert_eq!(
        warmup_pause_ms(Duration::from_millis(1), 60_000, 1.0, 2_000),
        2_000,
        "the max-warmup-pause cap wins over a larger background floor"
    );
}
