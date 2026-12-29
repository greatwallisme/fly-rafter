// Rust guideline compliant 2026-12-29
//! The RRULE occurrence evaluator (dsh `rrule.ts` period enumeration and
//! occurrence windows).

use jiff::Timestamp;

use super::rrule::{
    DAY_MS, Frequency, LAST_RRULE_WALL_MS, Prepared, civil_of_wall, days_from_civil, days_in_month,
    days_in_year, week_start_day, weekday_of_day, year_month_of_day,
};
use crate::domain::{MIN_FOUR_DIGIT_YEAR_MS, MS_OF_MAX_FOUR_DIGIT_YEAR, civil_from_days};

impl Prepared {
    /// Reads one explicit instant as UTC-shaped wall time in the rule zone.
    pub(super) fn wall_of(&self, epoch: i64) -> i64 {
        if self.time_zone == "UTC" {
            return epoch;
        }
        Timestamp::from_millisecond(epoch).map_or(epoch, |timestamp| {
            epoch + i64::from(self.zone.to_offset(timestamp).seconds()) * 1_000
        })
    }

    /// Resolves one UTC-shaped wall time to its earlier actual instant, or
    /// `None` inside a forward transition.
    pub(super) fn instant_of(&self, wall: i64) -> Option<i64> {
        if self.time_zone == "UTC" {
            return Some(wall);
        }
        if !(MIN_FOUR_DIGIT_YEAR_MS..=LAST_RRULE_WALL_MS).contains(&wall) {
            return None;
        }
        let (year, month, day, hour, minute, second) = civil_of_wall(wall);
        if !(100..=9_999).contains(&year) {
            return None;
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "the bounded year and two-digit fields fit the civil constructors"
        )]
        let (year_i16, month_i8, day_i8, hour_i8, minute_i8, second_i8) = (
            year as i16,
            month as i8,
            day as i8,
            hour as i8,
            minute as i8,
            second as i8,
        );
        let date = jiff::civil::Date::new(year_i16, month_i8, day_i8).ok()?;
        let time = jiff::civil::Time::new(hour_i8, minute_i8, second_i8, 0).ok()?;
        crate::domain::local_instant(&jiff::civil::DateTime::from_parts(date, time), &self.zone)
    }

    /// The period index containing one wall time.
    fn period_index(&self, wall: i64) -> i64 {
        match self.frequency {
            Frequency::Minutely => (wall - self.start).div_euclid(self.interval * 60_000),
            Frequency::Hourly => (wall - self.start).div_euclid(self.interval * 3_600_000),
            Frequency::Daily => {
                let start_day = self.start.div_euclid(DAY_MS);
                (wall.div_euclid(DAY_MS) - start_day).div_euclid(self.interval)
            }
            Frequency::Weekly => {
                let start_week = week_start_day(self.start.div_euclid(DAY_MS), self.week_start);
                let wall_week = week_start_day(wall.div_euclid(DAY_MS), self.week_start);
                (wall_week - start_week).div_euclid(7 * self.interval)
            }
            Frequency::Monthly => {
                let (start_year, start_month) = year_month_of_day(self.start.div_euclid(DAY_MS));
                let (wall_year, wall_month) = year_month_of_day(wall.div_euclid(DAY_MS));
                let start_month_abs = start_year * 12 + (start_month - 1);
                let wall_month_abs = wall_year * 12 + (wall_month - 1);
                (wall_month_abs - start_month_abs).div_euclid(self.interval)
            }
            Frequency::Yearly => {
                let (start_year, _) = year_month_of_day(self.start.div_euclid(DAY_MS));
                let (wall_year, _) = year_month_of_day(wall.div_euclid(DAY_MS));
                (wall_year - start_year).div_euclid(self.interval)
            }
        }
    }

    /// The wall start of one period, or `None` when it leaves the
    /// representable range.
    fn period_start_wall(&self, index: i64) -> Option<i64> {
        let start_day = self.start.div_euclid(DAY_MS);
        match self.frequency {
            Frequency::Minutely => self
                .start
                .checked_add(index.checked_mul(self.interval)?.checked_mul(60_000)?),
            Frequency::Hourly => self
                .start
                .checked_add(index.checked_mul(self.interval)?.checked_mul(3_600_000)?),
            Frequency::Daily => Some(
                start_day
                    .checked_add(index.checked_mul(self.interval)?)?
                    .checked_mul(DAY_MS)?,
            ),
            Frequency::Weekly => {
                let week = week_start_day(start_day, self.week_start);
                Some(
                    week.checked_add(index.checked_mul(self.interval)?.checked_mul(7)?)?
                        .checked_mul(DAY_MS)?,
                )
            }
            Frequency::Monthly => {
                let (start_year, start_month) = year_month_of_day(start_day);
                let month_abs = start_year
                    .checked_mul(12)?
                    .checked_add(start_month - 1)?
                    .checked_add(index.checked_mul(self.interval)?)?;
                let year = month_abs.div_euclid(12);
                let month = month_abs.rem_euclid(12) + 1;
                Some(days_from_civil(year, month, 1).checked_mul(DAY_MS)?)
            }
            Frequency::Yearly => {
                let (start_year, _) = year_month_of_day(start_day);
                let year = start_year.checked_add(index.checked_mul(self.interval)?)?;
                Some(days_from_civil(year, 1, 1).checked_mul(DAY_MS)?)
            }
        }
    }

    /// The sorted times of one day for DAILY or longer frequencies.
    fn times(&self) -> Vec<(i64, i64, i64)> {
        let (_, _, _, start_hour, start_minute, start_second) = civil_of_wall(self.start);
        let mut hours = self
            .values
            .list("BYHOUR")
            .map_or_else(|| vec![start_hour], <[i64]>::to_vec);
        let mut minutes = self
            .values
            .list("BYMINUTE")
            .map_or_else(|| vec![start_minute], <[i64]>::to_vec);
        let mut seconds = self
            .values
            .list("BYSECOND")
            .map_or_else(|| vec![start_second], <[i64]>::to_vec);
        hours.sort_unstable();
        minutes.sort_unstable();
        seconds.sort_unstable();
        let mut times = Vec::with_capacity(hours.len() * minutes.len() * seconds.len());
        for hour in &hours {
            for minute in &minutes {
                for second in &seconds {
                    times.push((*hour, *minute, *second));
                }
            }
        }
        times.sort_unstable();
        times
    }

    /// Whether one date passes the BYMONTH filter.
    fn month_matches(&self, month: i64) -> bool {
        self.values
            .list("BYMONTH")
            .is_none_or(|months| months.contains(&month))
    }

    /// Whether one day of month passes the BYMONTHDAY filter.
    fn month_day_matches(&self, day: i64, month_days: i64) -> bool {
        self.values
            .list("BYMONTHDAY")
            .is_none_or(|days| days.contains(&day) || days.contains(&(day - month_days - 1)))
    }

    /// Whether one day of year passes the BYYEARDAY filter.
    fn year_day_matches(&self, day_of_year: i64, year_days: i64) -> bool {
        self.values.list("BYYEARDAY").is_none_or(|days| {
            days.contains(&day_of_year) || days.contains(&(day_of_year - year_days - 1))
        })
    }

    /// Whether one date passes the BYWEEKNO filter.
    fn week_no_matches(&self, day: i64) -> bool {
        let Some(weeks) = self.values.list("BYWEEKNO") else {
            return true;
        };
        let (week_no, total) = week_number(day, self.week_start);
        weeks.contains(&week_no) || weeks.contains(&(week_no - total - 1))
    }

    /// Whether one date passes the BYDAY filter in its month or year scope.
    fn by_day_matches(&self, day: i64, month_scope: bool) -> bool {
        let Some(by_day) = self.values.by_day.as_ref() else {
            return true;
        };
        let weekday = weekday_of_day(day);
        let (year, month, date) = civil_from_days(day);
        let (year, month, date) = (year, i64::from(month), i64::from(date));
        let matches = |selector: &super::rrule::ByDaySelector| -> bool {
            if selector.weekday != weekday {
                return false;
            }
            let Some(ordinal) = selector.ordinal else {
                return true;
            };
            let (position, total) = if month_scope {
                let month_days = days_in_month(year, month);
                ((date - 1) / 7 + 1, (month_days - date) / 7 + 1)
            } else {
                let doy = day - days_from_civil(year, 1, 1) + 1;
                let year_days = days_in_year(year);
                let first = 1
                    + (i64::from(weekday) - i64::from(weekday_of_day(days_from_civil(year, 1, 1))))
                        .rem_euclid(7);
                ((doy - first).div_euclid(7) + 1, (year_days - doy) / 7 + 1)
            };
            if ordinal > 0 {
                position == ordinal
            } else {
                total == -ordinal
            }
        };
        by_day.selectors.iter().any(matches)
    }

    /// Whether one date passes every date-level filter of the rule.
    fn date_matches(&self, day: i64, month_scope: bool) -> bool {
        let (year, month, date) = civil_from_days(day);
        let (month, date) = (i64::from(month), i64::from(date));
        let month_days = days_in_month(year, month);
        let year_days = days_in_year(year);
        let day_of_year = day - days_from_civil(year, 1, 1) + 1;
        self.month_matches(month)
            && self.month_day_matches(date, month_days)
            && self.year_day_matches(day_of_year, year_days)
            && self.week_no_matches(day)
            && self.by_day_matches(day, month_scope)
    }

    /// The wall dates selected by one period (sorted, filtered to dates
    /// passing the date-level selectors).
    fn period_days(&self, index: i64) -> Vec<i64> {
        let start_day = self.start.div_euclid(DAY_MS);
        let mut days = Vec::new();
        match self.frequency {
            Frequency::Minutely | Frequency::Hourly | Frequency::Daily => {
                let Some(day) =
                    start_day.checked_add(index.checked_mul(self.interval).unwrap_or(i64::MAX))
                else {
                    return days;
                };
                if self.date_matches(day, false) {
                    days.push(day);
                }
            }
            Frequency::Weekly => {
                let week = week_start_day(start_day, self.week_start);
                let Some(week) = week.checked_add(
                    index
                        .checked_mul(self.interval)
                        .and_then(|step| step.checked_mul(7))
                        .unwrap_or(i64::MAX),
                ) else {
                    return days;
                };
                for offset in 0..7 {
                    let day = week.saturating_add(offset);
                    if self.date_matches(day, false) {
                        days.push(day);
                    }
                }
            }
            Frequency::Monthly => {
                let (start_year, start_month) = year_month_of_day(start_day);
                let Some(month_abs) = start_year
                    .checked_mul(12)
                    .and_then(|value| value.checked_add(start_month - 1))
                    .and_then(|value| value.checked_add(index.checked_mul(self.interval)?))
                else {
                    return days;
                };
                let year = month_abs.div_euclid(12);
                let month = month_abs.rem_euclid(12) + 1;
                let first = days_from_civil(year, month, 1);
                let month_days = days_in_month(year, month);
                for date in 1..=month_days {
                    let day = first + date - 1;
                    if self.date_matches(day, true) {
                        days.push(day);
                    }
                }
            }
            Frequency::Yearly => {
                let (start_year, _) = year_month_of_day(start_day);
                let Some(year) =
                    start_year.checked_add(index.checked_mul(self.interval).unwrap_or(i64::MAX))
                else {
                    return days;
                };
                let month_scope = self.values.lists.contains_key("BYMONTH");
                let first = days_from_civil(year, 1, 1);
                let year_days = days_in_year(year);
                for offset in 0..year_days {
                    let day = first + offset;
                    if self.date_matches(day, month_scope) {
                        days.push(day);
                    }
                }
            }
        }
        days
    }

    /// All candidate wall times of one period, sorted and filtered by
    /// DTSTART and BYSETPOS.
    fn period_candidates(&self, index: i64) -> Vec<i64> {
        if matches!(self.frequency, Frequency::Minutely | Frequency::Hourly) {
            let Some(wall) = self.period_start_wall(index) else {
                return Vec::new();
            };
            return if wall >= self.start && wall <= LAST_RRULE_WALL_MS {
                vec![wall]
            } else {
                Vec::new()
            };
        }
        let days = self.period_days(index);
        if days.is_empty() {
            return Vec::new();
        }
        let times = self.times();
        let mut walls = Vec::new();
        for day in days {
            for (hour, minute, second) in &times {
                let Some(wall) = day.checked_mul(DAY_MS).and_then(|value| {
                    value.checked_add((hour * 3_600 + minute * 60 + second) * 1_000)
                }) else {
                    continue;
                };
                if wall >= self.start && wall <= LAST_RRULE_WALL_MS {
                    walls.push(wall);
                }
            }
        }
        walls.sort_unstable();
        walls.dedup();
        let Some(positions) = self.values.list("BYSETPOS") else {
            return walls;
        };
        let total = i64::try_from(walls.len()).unwrap_or(i64::MAX);
        let mut selected = Vec::new();
        for position in positions {
            let index = if *position > 0 {
                position - 1
            } else {
                total + position
            };
            if index >= 0
                && index < total
                && let Ok(index) = usize::try_from(index)
                && let Some(wall) = walls.get(index)
            {
                selected.push(*wall);
            }
        }
        selected.sort_unstable();
        selected.dedup();
        selected
    }

    /// Whether the rule can generate any wall time inside the range.
    pub(super) fn has_candidate(&self) -> bool {
        *self.has_candidate.get_or_init(|| {
            if matches!(self.frequency, Frequency::Minutely | Frequency::Hourly) {
                return true;
            }
            let cycle = self.frequency.cycle_periods();
            let periods = cycle / gcd(self.interval, cycle);
            for index in 0..periods {
                let Some(period_start) = self.period_start_wall(index) else {
                    return false;
                };
                if period_start > LAST_RRULE_WALL_MS {
                    return false;
                }
                if !self.period_candidates(index).is_empty() {
                    return true;
                }
            }
            false
        })
    }

    /// Enumerates actual occurrences from DTSTART through the first
    /// occurrence after `decision`, counting at most `count` instances.
    pub(super) fn count_window(&self, decision: i64, count: i64) -> (Option<i64>, Option<i64>) {
        let mut latest = None;
        let mut next = None;
        let mut remaining = count;
        let mut last_instant = None;
        let mut index = 0_i64;
        'outer: while let Some(period_start) = self.period_start_wall(index) {
            if period_start > LAST_RRULE_WALL_MS {
                break;
            }
            for wall in self.period_candidates(index) {
                let Some(instant) = self.instant_of(wall) else {
                    continue;
                };
                if last_instant == Some(instant) {
                    continue;
                }
                last_instant = Some(instant);
                if instant > decision {
                    if instant <= MS_OF_MAX_FOUR_DIGIT_YEAR {
                        next = Some(instant);
                    }
                    break 'outer;
                }
                latest = Some(instant);
                remaining -= 1;
                if remaining == 0 {
                    break 'outer;
                }
            }
            index += 1;
        }
        (latest, next)
    }

    /// Finds the first actual occurrence strictly after `bound`.
    pub(super) fn scan_next(&self, bound: i64, from_wall: i64) -> Option<i64> {
        let mut index = self.period_index(from_wall).max(0);
        loop {
            let period_start = self.period_start_wall(index)?;
            if period_start > LAST_RRULE_WALL_MS {
                return None;
            }
            for wall in self.period_candidates(index) {
                if wall > self.limit.saturating_add(DAY_MS) {
                    return None;
                }
                let Some(instant) = self.instant_of(wall) else {
                    continue;
                };
                if instant > bound {
                    return (instant <= self.limit && instant <= MS_OF_MAX_FOUR_DIGIT_YEAR)
                        .then_some(instant);
                }
            }
            index = index.checked_add(1)?;
        }
    }

    /// Resolves the latest due occurrence at or before the bound and the
    /// first later occurrence without COUNT.
    pub(super) fn resolve_window(&self, saved: i64, accepted: i64) -> (Option<i64>, Option<i64>) {
        let bound = accepted.min(self.limit);
        let bound_wall = self.wall_of(bound);
        let first_period = self.period_index(bound_wall).max(0);
        let mut latest = None;
        let mut next = None;
        let mut index = first_period;
        'forward: while let Some(period_start) = self.period_start_wall(index) {
            if period_start > LAST_RRULE_WALL_MS {
                break;
            }
            for wall in self.period_candidates(index) {
                if wall > self.limit.saturating_add(DAY_MS) {
                    break 'forward;
                }
                let Some(instant) = self.instant_of(wall) else {
                    continue;
                };
                if instant <= bound {
                    if latest.is_none_or(|value| instant > value) {
                        latest = Some(instant);
                    }
                } else {
                    if instant <= self.limit && instant <= MS_OF_MAX_FOUR_DIGIT_YEAR {
                        next = Some(instant);
                    }
                    break 'forward;
                }
            }
            let Some(next_index) = index.checked_add(1) else {
                break;
            };
            index = next_index;
        }
        if latest.is_none() {
            let saved_wall = self.wall_of(saved);
            let floor_period = if saved_wall <= self.start {
                0
            } else {
                self.period_index(saved_wall).max(0)
            };
            let mut back = first_period;
            while back > floor_period {
                back -= 1;
                for wall in self.period_candidates(back).into_iter().rev() {
                    let Some(instant) = self.instant_of(wall) else {
                        continue;
                    };
                    if instant <= bound {
                        latest = Some(instant);
                        break;
                    }
                }
                if latest.is_some() {
                    break;
                }
            }
        }
        (latest, next)
    }
}

/// Greatest common divisor of two positive integers.
const fn gcd(mut left: i64, mut right: i64) -> i64 {
    while right != 0 {
        let remainder = left % right;
        left = right;
        right = remainder;
    }
    left
}

/// Week number of one day and the number of weeks in its week-year.
fn week_number(day: i64, week_start: u8) -> (i64, i64) {
    let week_start_day_of_date = week_start_day(day, week_start);
    let (year_of_start, _, _) = civil_from_days(week_start_day_of_date);
    let (year_of_end, _, _) = civil_from_days(week_start_day_of_date + 6);
    let days_in_old = if year_of_start == year_of_end {
        7
    } else {
        days_from_civil(year_of_start + 1, 1, 1) - week_start_day_of_date
    };
    let week_year = if days_in_old >= 4 {
        year_of_start
    } else {
        year_of_start + 1
    };
    let first_week_start = week_start_day(days_from_civil(week_year, 1, 4), week_start);
    let week_no = (week_start_day_of_date - first_week_start) / 7 + 1;
    let last_week_start = week_start_day(days_from_civil(week_year, 12, 28), week_start);
    let total = (last_week_start - first_week_start) / 7 + 1;
    (week_no, total)
}
