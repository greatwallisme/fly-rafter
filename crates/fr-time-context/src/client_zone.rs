// Rust guideline compliant 2026-12-31
//! Client-zone canonicalization (dsh `canonicalClientTimeZone` 1:1).
//!
//! The dsh `@deepseek-ai/dsh-util-time` boundary validator accepts only a
//! canonical `UTC` or IANA `Area/Location` name: the wire shape is checked
//! first, then ICU's canonical spelling (the generated CLDR alias table
//! here), then the platform's tzdb serves the name. The SDK entry records
//! this canonical name on every prompt; the omitted case samples the
//! process zone and canonicalizes it the same way.

use jiff::tz::TimeZone;

use crate::request_zone::is_iana_area_location;
use crate::zone_aliases::canonical_name;

/// Validates and canonicalizes one caller-supplied zone (the dsh
/// `canonicalClientTimeZone`).
///
/// Returns `None` for a blank or padded value, a name that is neither
/// `UTC` nor `Area/Location`, an alias the CLDR table folds, or a name the
/// bundled tzdb does not serve.
#[must_use]
pub fn canonical_client_time_zone(value: &str) -> Option<String> {
    if value.is_empty() || value.trim() != value {
        return None;
    }
    if value != "UTC" && !is_iana_area_location(value) {
        return None;
    }
    // The CLDR table answers ICU's `resolvedOptions().timeZone`; the
    // alias lookup comes first so a spelling like `US/Eastern` resolves
    // to its canonical target before the tzdb availability check.
    let canonical = canonical_name(value);
    TimeZone::get(canonical).ok()?;
    Some(canonical.to_owned())
}

/// Samples the current process zone and canonicalizes it (the dsh
/// omitted-`timeZone` arm).
///
/// Returns `None` when the system zone has no IANA identity (the dsh
/// ICU `undefined`/`Etc/Unknown`/offset arms).
#[must_use]
pub fn process_client_time_zone() -> Option<String> {
    let zone = TimeZone::try_system().ok()?;
    let name = zone.iana_name()?;
    let canonical = canonical_name(name);
    TimeZone::get(canonical).ok()?;
    Some(canonical.to_owned())
}

#[cfg(test)]
mod tests;
