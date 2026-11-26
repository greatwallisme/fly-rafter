// Rust guideline compliant 2026-11-26
//! The ISO-8601 canonical instant (the dsh `new Date().toISOString()`
//! shape).
//!
//! Four-digit-year UTC with millisecond precision. The schedule
//! domain owns the identical algorithm; workspace duplicates it rather
//! than crossing a crate dependency into a tool artifact (the dsh
//! packages are likewise independent; a shared leaf would be a new
//! crate for three lines).

/// Renders one epoch-millisecond instant as the canonical ISO-8601
/// UTC calendar string (`YYYY-MM-DDTHH:MM:SS.sssZ`).
#[must_use]
pub fn canonical_instant(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let millis_of_day = ms.rem_euclid(86_400_000);
    let (year, month, day) = civil_from_days(days);
    let hour = millis_of_day / 3_600_000;
    let minute = (millis_of_day % 3_600_000) / 60_000;
    let second = (millis_of_day % 60_000) / 1_000;
    let millis = millis_of_day % 1_000;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

/// Converts epoch days to a proleptic-Gregorian calendar date (the
/// Hinnant `civil_from_days` algorithm; the cast judgment mirrors the
/// schedule domain's own copy).
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the algorithm yields months 1 through 12 and days 1 through 31"
)]
pub const fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = if month <= 2 { year + 1 } else { year };
    (year, month as u32, day as u32)
}

#[cfg(test)]
mod tests {
    use super::canonical_instant;

    #[test]
    fn the_instant_matches_the_dsh_isoscope() {
        // 2026-11-26T00:00:00.000Z
        assert_eq!(
            canonical_instant(1_795_651_200_000),
            "2026-11-26T00:00:00.000Z"
        );
        // The epoch itself.
        assert_eq!(canonical_instant(0), "1970-01-01T00:00:00.000Z");
        // A millisecond tail survives.
        assert_eq!(canonical_instant(1), "1970-01-01T00:00:00.001Z");
    }
}
