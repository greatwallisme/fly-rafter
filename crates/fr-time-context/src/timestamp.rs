// Rust guideline compliant 2026-11-26
//! ISO-shaped time-context timestamp formatting (dsh
//! `packages/context/time-context/src/timestamp.ts` 1:1).
//!
//! The dsh formatter is `Intl.DateTimeFormat('en-US', { year: 'numeric',
//! month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit',
//! second: '2-digit', hourCycle: 'h23', timeZoneName: 'longOffset' })`,
//! whose `formatToParts` output the package reassembles as
//! `{year}-{month}-{day}T{hour}:{minute}:{second}{offset}[{timeZone}]`.
//! The offset comes from the `timeZoneName` part with the `GMT` prefix
//! sliced off (`GMT` alone, the UTC form, is rewritten to `GMT+00:00`
//! first).
//!
//! jiff carries the calendar arithmetic; the assembly rules above are
//! reproduced literally so the emitted text stays byte-identical for the
//! same instant and zone.

use jiff::Timestamp;
use jiff::tz::TimeZone;

/// The zone a reading formats in: an IANA name, or the process zone.
///
/// The dsh formatter resolves the requested zone once and keeps it; the
/// resolved IANA name is what the bracketed suffix carries, so the two
/// facts travel together here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayZone {
    /// The jiff zone the instant is resolved in.
    zone: TimeZone,
    /// The canonical IANA name rendered in the bracketed suffix.
    name: String,
}

impl DisplayZone {
    /// Resolves one explicit IANA `time-zone` (the dsh
    /// `createTimestampFormatter(timeZone)` arm).
    ///
    /// The dsh formatter keeps whatever `resolvedOptions().timeZone`
    /// answers, so an ICU alias is accepted here and renders under its
    /// canonical name (the `time-zone` row is deployment configuration,
    /// not a browser-supplied value — only the latter carries the dsh
    /// canonical check).
    ///
    /// # Errors
    ///
    /// Returns the resolution text when jiff cannot serve the name. The
    /// activation turns this into the dsh `invalid IANA timeZone` refusal.
    pub fn resolve(name: &str) -> Result<Self, String> {
        let canonical = crate::zone_aliases::canonical_name(name);
        let zone = TimeZone::get(canonical)
            .map_err(|error| format!("unknown time zone \"{name}\": {error}"))?;
        Ok(Self {
            zone,
            name: canonical.to_owned(),
        })
    }

    /// Resolves the process zone (the dsh omitted-`timeZone` arm).
    ///
    /// The dsh twin resolves `Intl.DateTimeFormat().resolvedOptions()
    /// .timeZone` once at plugin load and keeps that value even when the
    /// process `TZ` changes afterwards.
    ///
    /// # Errors
    ///
    /// Returns the resolution text when the process zone has no IANA
    /// identity — jiff's `Etc/Unknown` fallback reports `None` from
    /// `iana_name`, and the dsh twin throws
    /// `failed to resolve the system time zone` there too.
    pub fn process() -> Result<Self, String> {
        let zone = TimeZone::try_system()
            .map_err(|error| format!("the system time zone is unavailable: {error}"))?;
        let name = zone
            .iana_name()
            .ok_or_else(|| "the system time zone has no IANA identity".to_owned())?;
        // The system link may name an ICU alias (`/etc/localtime` usually
        // points at a canonical path, but not always); the reading renders
        // the canonical spelling, as ICU's `resolvedOptions` would.
        let canonical = crate::zone_aliases::canonical_name(name).to_owned();
        Ok(Self {
            zone,
            name: canonical,
        })
    }

    /// The canonical IANA name the reading renders in brackets.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// Formats one epoch-millisecond instant in this zone (dsh
/// `formatTimestamp(now, formatter, timeZone)`).
///
/// # Errors
///
/// Returns the range refusal when the millisecond value falls outside
/// jiff's representable instants (the dsh side has no such bound, but an
/// out-of-range clock read is a caller bug worth naming).
pub fn format_timestamp(now_ms: i64, zone: &DisplayZone) -> Result<String, String> {
    let timestamp = Timestamp::from_millisecond(now_ms)
        .map_err(|error| format!("instant {now_ms} is out of range: {error}"))?;
    let zoned = timestamp.to_zoned(zone.zone.clone());
    let civil = zoned.datetime();
    let offset = zoned.offset();
    Ok(format!(
        "{year}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{offset}[{name}]",
        year = civil.year(),
        month = civil.month(),
        day = civil.day(),
        hour = civil.hour(),
        minute = civil.minute(),
        second = civil.second(),
        offset = render_offset(offset.seconds()),
        name = zone.name,
    ))
}

/// Renders one whole-second offset the way the dsh `timeZoneName` slice
/// does: `+HH:MM`, with a negative offset keeping its sign.
///
/// The dsh expression is `parts.timeZoneName.replace(/^GMT$/, 'GMT+00:00')
/// .slice(3)`: `longOffset` yields `GMT+08:00` / `GMT-04:00` / `GMT`, and
/// slicing the `GMT` prefix leaves `+08:00` / `-04:00` / `+00:00`.
fn render_offset(seconds: i32) -> String {
    let sign = if seconds < 0 { '-' } else { '+' };
    let total = seconds.unsigned_abs();
    let hours = total / 3_600;
    let minutes = (total % 3_600) / 60;
    format!("{sign}{hours:02}:{minutes:02}")
}

#[cfg(test)]
mod tests {
    use super::{DisplayZone, format_timestamp, render_offset};

    /// 2026-07-14T00:00:00.000Z — the dsh suite's `BASE`.
    const BASE: i64 = 1_783_987_200_000;

    fn zone(name: &str) -> DisplayZone {
        DisplayZone::resolve(name).expect("the zone resolves")
    }

    #[test]
    fn a_reading_renders_the_iso_shape_with_offset_and_zone() {
        // The dsh suite's first reading: BASE + 90_061_000 in Shanghai.
        let text = format_timestamp(BASE + 90_061_000, &zone("Asia/Shanghai"))
            .expect("the instant formats");
        assert_eq!(text, "2026-07-15T09:01:01+08:00[Asia/Shanghai]");
    }

    #[test]
    fn a_negative_offset_keeps_its_sign() {
        // The dsh browser-zone case: BASE in New York is 20:00 the day
        // before, at -04:00 (EDT).
        let text = format_timestamp(BASE, &zone("America/New_York")).expect("the instant formats");
        assert_eq!(text, "2026-07-13T20:00:00-04:00[America/New_York]");
    }

    #[test]
    fn utc_renders_the_zero_offset_form() {
        let text = format_timestamp(BASE, &zone("UTC")).expect("the instant formats");
        assert_eq!(text, "2026-07-14T00:00:00+00:00[UTC]");
    }

    #[test]
    fn the_offset_renderer_matches_the_dsh_slice() {
        // `GMT` -> `GMT+00:00` -> slice(3) -> `+00:00`.
        assert_eq!(render_offset(0), "+00:00");
        assert_eq!(render_offset(28_800), "+08:00");
        assert_eq!(render_offset(-14_400), "-04:00");
        assert_eq!(render_offset(19_800), "+05:30");
        assert_eq!(render_offset(-34_200), "-09:30");
    }

    #[test]
    fn an_unknown_zone_is_refused() {
        let error = DisplayZone::resolve("Not/A_Real_Zone").expect_err("the zone is unknown");
        assert!(error.contains("Not/A_Real_Zone"), "{error}");
    }
}
