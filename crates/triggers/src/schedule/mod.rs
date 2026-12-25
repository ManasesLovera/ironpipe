//! Schedule calculation: intervals and five-field cron in a time zone.
//!
//! Time zones come from `chrono-tz` and accept IANA names such as
//! `America/Santo_Domingo`. Cron expressions have five fields (minute, hour, day of
//! month, month, and day of week) and are evaluated in the workflow time zone.
//!
//! Daylight saving rules:
//!
//! - A time skipped by a spring-forward change runs once at the first valid time
//!   after the change.
//! - A time repeated by a fall-back change runs once, at the first occurrence.
//! - These rules apply to fixed-time cron expressions: those whose minute and hour
//!   fields contain no wildcard or step, including lists and ranges such as
//!   `30 2,14 * * *` and `0-30 1 * * *`.
//! - Wildcard and step patterns such as `*/30 * * * *` follow elapsed time instead:
//!   times in a gap do not exist and are skipped, and a repeated wall time runs on
//!   both passes.
//! - Intervals count elapsed time from the previous fire time, so they do not drift
//!   and are not affected by daylight saving changes.

use chrono::{DateTime, TimeDelta, Utc};
use chrono_tz::Tz;
use croner::Cron;
use croner::parser::{CronParser, FixedTimeRule};
use serde_json::Value;

/// Number of fields a cron expression must have.
pub const CRON_FIELDS: usize = 5;

/// Interval used when a schedule omits `interval` (one hour).
pub const DEFAULT_INTERVAL_MS: i64 = 3_600_000;

/// Missed schedule times that are at most this many seconds late still count as an
/// on-time fire. Later ones follow the missed-run policy.
pub const ON_TIME_GRACE_SECONDS: i64 = 60;

/// What happens to fire times that were missed while the server was stopped or
/// asleep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MissedRunPolicy {
    /// Skips every missed time and waits for the next one.
    Skip,
    /// Starts one run for the latest missed time.
    RunLatest,
}

/// The timing of a schedule, without its policy options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduleKind {
    /// A fixed elapsed time between fire times.
    Interval {
        /// Time between fire times.
        every: TimeDelta,
    },
    /// A five-field cron expression in the schedule's time zone.
    Cron(Box<Cron>),
}

/// A schedule trigger's parsed parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schedule {
    timezone: Tz,
    kind: ScheduleKind,
    missed_run_policy: MissedRunPolicy,
    skip_if_running: bool,
}

/// A schedule parameter or calculation error.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ScheduleError {
    /// The time zone is missing or not an IANA name.
    #[error("Choose a valid timezone.")]
    InvalidTimezone,
    /// The interval is zero or negative.
    #[error("Enter a positive number of milliseconds.")]
    InvalidInterval,
    /// The mode is neither `interval` nor `cron`.
    #[error("Unknown schedule mode {0:?}. Use \"interval\" or \"cron\".")]
    InvalidMode(String),
    /// The cron expression is empty, has the wrong number of fields, or is invalid.
    #[error("Use a five-field cron expression, such as \"0 9 * * 1-5\".")]
    InvalidCron,
    /// The missed-run policy is neither `skip` nor `run_latest`.
    #[error("Unknown missed-run policy {0:?}. Use \"skip\" or \"run_latest\".")]
    InvalidMissedRunPolicy(String),
    /// No future time matches the schedule.
    #[error("No future time matches this schedule. Check its fields.")]
    NoOccurrence,
}

impl Schedule {
    /// Parses a `trigger.schedule` step's parameters in the workflow's time zone.
    ///
    /// # Errors
    ///
    /// Returns [`ScheduleError`] for an invalid time zone, mode, interval, cron
    /// expression, or missed-run policy.
    pub fn from_params(params: &Value, timezone: &str) -> Result<Self, ScheduleError> {
        let timezone = parse_timezone(timezone)?;
        let kind = match params
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("interval")
        {
            "interval" => {
                let every_ms = params
                    .get("interval")
                    .and_then(Value::as_i64)
                    .unwrap_or(DEFAULT_INTERVAL_MS);
                if every_ms <= 0 {
                    return Err(ScheduleError::InvalidInterval);
                }
                let every =
                    TimeDelta::try_milliseconds(every_ms).ok_or(ScheduleError::InvalidInterval)?;
                ScheduleKind::Interval { every }
            }
            "cron" => {
                let expression = params.get("cron").and_then(Value::as_str).unwrap_or("");
                ScheduleKind::Cron(Box::new(parse_cron(expression)?))
            }
            other => return Err(ScheduleError::InvalidMode(other.to_owned())),
        };
        let missed_run_policy = match params
            .get("missed_run_policy")
            .and_then(Value::as_str)
            .unwrap_or("skip")
        {
            "skip" => MissedRunPolicy::Skip,
            "run_latest" => MissedRunPolicy::RunLatest,
            other => return Err(ScheduleError::InvalidMissedRunPolicy(other.to_owned())),
        };
        Ok(Self {
            timezone,
            kind,
            missed_run_policy,
            skip_if_running: params
                .get("skip_if_running")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }

    /// Creates a cron schedule with the default policy, for previews and tests.
    ///
    /// # Errors
    ///
    /// Returns [`ScheduleError`] for an invalid time zone or cron expression.
    pub fn cron(expression: &str, timezone: &str) -> Result<Self, ScheduleError> {
        Ok(Self {
            timezone: parse_timezone(timezone)?,
            kind: ScheduleKind::Cron(Box::new(parse_cron(expression)?)),
            missed_run_policy: MissedRunPolicy::Skip,
            skip_if_running: false,
        })
    }

    /// The schedule's time zone.
    #[must_use]
    pub fn timezone(&self) -> Tz {
        self.timezone
    }

    /// How missed fire times are handled.
    #[must_use]
    pub fn missed_run_policy(&self) -> MissedRunPolicy {
        self.missed_run_policy
    }

    /// Whether a fire is skipped while the previous run is still active.
    #[must_use]
    pub fn skip_if_running(&self) -> bool {
        self.skip_if_running
    }

    /// The timing of the schedule.
    #[must_use]
    pub fn kind(&self) -> &ScheduleKind {
        &self.kind
    }

    /// The first fire time strictly after `after`.
    ///
    /// For an interval this is `after` plus the interval, so firing late never
    /// drifts the schedule. For cron, times skipped or repeated by daylight saving
    /// follow the rules in the module documentation.
    ///
    /// # Errors
    ///
    /// Returns [`ScheduleError::NoOccurrence`] when the expression never matches
    /// again, or when the resulting time is out of range.
    pub fn next_after(&self, after: DateTime<Utc>) -> Result<DateTime<Utc>, ScheduleError> {
        match &self.kind {
            ScheduleKind::Interval { every } => after
                .checked_add_signed(*every)
                .ok_or(ScheduleError::NoOccurrence),
            ScheduleKind::Cron(cron) => {
                let local = after.with_timezone(&self.timezone);
                let next = cron
                    .find_next_occurrence(&local, false)
                    .map_err(|_| ScheduleError::NoOccurrence)?;
                Ok(next.with_timezone(&Utc))
            }
        }
    }

    /// The latest fire time in `(base, before]`, if there is one.
    ///
    /// `base` is the previous fire time, or the schedule's start time when it has
    /// not fired. For an interval it anchors the grid, so the returned time is
    /// `base + k * every` for the largest `k >= 1` not after `before`.
    ///
    /// # Errors
    ///
    /// Returns [`ScheduleError::NoOccurrence`] when the cron search fails.
    pub fn latest_at_or_before(
        &self,
        base: DateTime<Utc>,
        before: DateTime<Utc>,
    ) -> Result<Option<DateTime<Utc>>, ScheduleError> {
        if before <= base {
            return Ok(None);
        }
        match &self.kind {
            ScheduleKind::Interval { every } => {
                let delta_ms = (before - base).num_milliseconds();
                let every_ms = every.num_milliseconds();
                if delta_ms < every_ms {
                    return Ok(None);
                }
                let remainder = TimeDelta::try_milliseconds(delta_ms % every_ms)
                    .ok_or(ScheduleError::NoOccurrence)?;
                Ok(before.checked_sub_signed(remainder))
            }
            ScheduleKind::Cron(cron) => {
                let local = before.with_timezone(&self.timezone);
                let previous = cron
                    .find_previous_occurrence(&local, true)
                    .map_err(|_| ScheduleError::NoOccurrence)?
                    .with_timezone(&Utc);
                Ok((previous > base).then_some(previous))
            }
        }
    }
}

/// The next `count` fire times of a cron expression in `timezone`, after `now`.
///
/// # Errors
///
/// Returns [`ScheduleError`] for an invalid time zone or cron expression, or when
/// the expression has no future match.
pub fn preview_cron(
    expression: &str,
    timezone: &str,
    now: DateTime<Utc>,
    count: usize,
) -> Result<Vec<DateTime<Utc>>, ScheduleError> {
    let schedule = Schedule::cron(expression, timezone)?;
    preview(&schedule, now, count)
}

fn preview(
    schedule: &Schedule,
    now: DateTime<Utc>,
    count: usize,
) -> Result<Vec<DateTime<Utc>>, ScheduleError> {
    let mut times = Vec::with_capacity(count);
    let mut cursor = now;
    for _ in 0..count {
        let next = schedule.next_after(cursor)?;
        times.push(next);
        cursor = next;
    }
    Ok(times)
}

fn parse_timezone(timezone: &str) -> Result<Tz, ScheduleError> {
    timezone
        .trim()
        .parse::<Tz>()
        .map_err(|_| ScheduleError::InvalidTimezone)
}

fn parse_cron(expression: &str) -> Result<Cron, ScheduleError> {
    let expression = expression.trim();
    if expression.split_whitespace().count() != CRON_FIELDS {
        return Err(ScheduleError::InvalidCron);
    }
    CronParser::builder()
        .fixed_time_rule(FixedTimeRule::NoWildcard)
        .build()
        .parse(expression)
        .map_err(|_| ScheduleError::InvalidCron)
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone as _;
    use serde_json::json;

    use super::*;

    fn utc(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(year, month, day, hour, minute, second)
            .single()
            .unwrap()
    }

    fn interval(ms: i64) -> Schedule {
        Schedule::from_params(&json!({ "mode": "interval", "interval": ms }), "UTC").unwrap()
    }

    fn cron(expression: &str, timezone: &str) -> Schedule {
        Schedule::cron(expression, timezone).unwrap()
    }

    #[test]
    fn parses_interval_and_policy_options() {
        let schedule = Schedule::from_params(
            &json!({
                "mode": "interval",
                "interval": 1_500,
                "missed_run_policy": "run_latest",
                "skip_if_running": true,
            }),
            "America/Santo_Domingo",
        )
        .unwrap();
        assert_eq!(schedule.timezone().name(), "America/Santo_Domingo");
        assert_eq!(schedule.missed_run_policy(), MissedRunPolicy::RunLatest);
        assert!(schedule.skip_if_running());
        assert_eq!(
            schedule.kind(),
            &ScheduleKind::Interval {
                every: TimeDelta::milliseconds(1_500)
            }
        );

        let defaults = Schedule::from_params(&json!({}), "UTC").unwrap();
        assert_eq!(defaults.missed_run_policy(), MissedRunPolicy::Skip);
        assert!(!defaults.skip_if_running());
        assert_eq!(
            defaults.kind(),
            &ScheduleKind::Interval {
                every: TimeDelta::milliseconds(DEFAULT_INTERVAL_MS)
            }
        );
    }

    #[test]
    fn rejects_invalid_parameters() {
        assert_eq!(
            Schedule::from_params(&json!({}), "Not/AZone"),
            Err(ScheduleError::InvalidTimezone)
        );
        assert_eq!(
            Schedule::from_params(&json!({ "mode": "interval", "interval": 0 }), "UTC"),
            Err(ScheduleError::InvalidInterval)
        );
        assert_eq!(
            Schedule::from_params(&json!({ "mode": "interval", "interval": -5 }), "UTC"),
            Err(ScheduleError::InvalidInterval)
        );
        assert_eq!(
            Schedule::from_params(&json!({ "mode": "yearly" }), "UTC"),
            Err(ScheduleError::InvalidMode("yearly".to_owned()))
        );
        assert_eq!(
            Schedule::from_params(&json!({ "mode": "cron", "cron": "0 9 * *" }), "UTC"),
            Err(ScheduleError::InvalidCron)
        );
        assert_eq!(
            Schedule::from_params(&json!({ "mode": "cron", "cron": "0 0 9 * * *" }), "UTC"),
            Err(ScheduleError::InvalidCron)
        );
        assert_eq!(
            Schedule::from_params(&json!({ "mode": "cron", "cron": "" }), "UTC"),
            Err(ScheduleError::InvalidCron)
        );
        assert_eq!(
            Schedule::from_params(&json!({ "mode": "cron", "cron": "61 * * * *" }), "UTC"),
            Err(ScheduleError::InvalidCron)
        );
        assert_eq!(
            Schedule::from_params(
                &json!({ "mode": "interval", "missed_run_policy": "always" }),
                "UTC"
            ),
            Err(ScheduleError::InvalidMissedRunPolicy("always".to_owned()))
        );
    }

    #[test]
    fn intervals_never_drift() {
        let schedule = interval(7_000);
        let start = utc(2026, 1, 1, 0, 0, 0);
        let mut previous = start;
        for step in 1..=1_000u32 {
            let next = schedule.next_after(previous).unwrap();
            assert_eq!(
                next,
                start + TimeDelta::milliseconds(7_000 * i64::from(step))
            );
            // Late wake-ups still count from the scheduled time, not from the wake.
            let late = next + TimeDelta::seconds(3);
            assert_eq!(
                schedule.latest_at_or_before(previous, late).unwrap(),
                Some(next)
            );
            previous = next;
        }
    }

    #[test]
    fn interval_missed_times_and_grid_anchor() {
        let schedule = interval(10_000);
        let anchor = utc(2026, 1, 1, 0, 0, 0);
        // No fire before one full interval.
        assert_eq!(
            schedule
                .latest_at_or_before(anchor, anchor + TimeDelta::seconds(9))
                .unwrap(),
            None
        );
        let expected = anchor + TimeDelta::seconds(30);
        assert_eq!(
            schedule
                .latest_at_or_before(anchor, anchor + TimeDelta::seconds(34))
                .unwrap(),
            Some(expected)
        );
        // The grid stays anchored to the previous fire time.
        let next = schedule.next_after(expected).unwrap();
        assert_eq!(next, anchor + TimeDelta::seconds(40));
        assert_eq!(
            schedule
                .latest_at_or_before(expected, expected + TimeDelta::seconds(25))
                .unwrap(),
            Some(expected + TimeDelta::seconds(20))
        );
    }

    #[test]
    fn cron_uses_the_workflow_timezone_and_weekdays() {
        // Friday 2026-01-02 14:00 UTC is 09:00 in New York (EST).
        let schedule = cron("0 9 * * 1-5", "America/New_York");
        let friday = utc(2026, 1, 2, 14, 0, 0);
        let monday = utc(2026, 1, 5, 14, 0, 0);
        assert_eq!(
            schedule.next_after(friday - TimeDelta::seconds(1)).unwrap(),
            friday
        );
        assert_eq!(schedule.next_after(friday).unwrap(), monday);
        // Saturday and Sunday are skipped.
        assert_eq!(
            schedule.next_after(monday).unwrap(),
            utc(2026, 1, 6, 14, 0, 0)
        );
        assert_eq!(
            schedule
                .latest_at_or_before(friday - TimeDelta::days(10), friday)
                .unwrap(),
            Some(friday)
        );
    }

    #[test]
    fn cron_skips_missing_times_on_spring_forward() {
        // New York jumps from 02:00 EST to 03:00 EDT on 2026-03-08.
        let schedule = cron("30 2 * * *", "America/New_York");
        let midnight = utc(2026, 3, 8, 5, 0, 0); // 00:00 EST
        let next = schedule.next_after(midnight).unwrap();
        // 02:30 does not exist, so it runs once at 03:00 EDT (07:00 UTC).
        assert_eq!(next, utc(2026, 3, 8, 7, 0, 0));
        // The next day is back to the normal offset: 02:30 EDT is 06:30 UTC.
        assert_eq!(
            schedule.next_after(next).unwrap(),
            utc(2026, 3, 9, 6, 30, 0)
        );
        // Looking back from just after the transition finds the same fire time once.
        assert_eq!(
            schedule
                .latest_at_or_before(midnight, utc(2026, 3, 8, 7, 30, 0))
                .unwrap(),
            Some(utc(2026, 3, 8, 7, 0, 0))
        );
        assert_eq!(
            schedule
                .latest_at_or_before(midnight, utc(2026, 3, 8, 6, 59, 59))
                .unwrap(),
            None
        );
    }

    #[test]
    fn cron_runs_repeated_times_once_on_fall_back() {
        // New York repeats 01:00 to 02:00 on 2026-11-01.
        let schedule = cron("30 1 * * *", "America/New_York");
        let midnight = utc(2026, 11, 1, 4, 0, 0); // 00:00 EDT
        let first = utc(2026, 11, 1, 5, 30, 0); // 01:30 EDT
        let second = utc(2026, 11, 1, 6, 30, 0); // 01:30 EST, the same wall time
        assert_eq!(schedule.next_after(midnight).unwrap(), first);
        // The repeated wall time is not fired a second time.
        assert_eq!(
            schedule.next_after(first).unwrap(),
            utc(2026, 11, 2, 6, 30, 0)
        );
        assert_eq!(
            schedule.next_after(first + TimeDelta::seconds(1)).unwrap(),
            utc(2026, 11, 2, 6, 30, 0)
        );
        // A previous lookup during the repeated hour still picks the first one.
        assert_eq!(
            schedule.latest_at_or_before(midnight, second).unwrap(),
            Some(first)
        );
    }

    #[test]
    fn cron_lists_and_ranges_keep_the_daylight_saving_rules() {
        // Spring forward: lists and ranges in the hour field still treat 02:30 as a
        // fixed time, so it runs once at the next valid time (03:00 EDT).
        let spring_midnight = utc(2026, 3, 8, 5, 0, 0);
        let list = cron("30 2,14 * * *", "America/New_York");
        let first = list.next_after(spring_midnight).unwrap();
        assert_eq!(first, utc(2026, 3, 8, 7, 0, 0));
        assert_eq!(list.next_after(first).unwrap(), utc(2026, 3, 8, 18, 30, 0));
        assert_eq!(
            list.next_after(utc(2026, 3, 8, 18, 30, 0)).unwrap(),
            utc(2026, 3, 9, 6, 30, 0)
        );

        let minutes = cron("0,30 2 * * *", "America/New_York");
        let first = minutes.next_after(spring_midnight).unwrap();
        assert_eq!(first, utc(2026, 3, 8, 7, 0, 0));
        assert_eq!(minutes.next_after(first).unwrap(), utc(2026, 3, 9, 6, 0, 0));

        let range = cron("30 2-4 * * *", "America/New_York");
        let first = range.next_after(spring_midnight).unwrap();
        assert_eq!(first, utc(2026, 3, 8, 7, 0, 0));
        assert_eq!(range.next_after(first).unwrap(), utc(2026, 3, 8, 7, 30, 0));
        assert_eq!(
            range.next_after(utc(2026, 3, 8, 7, 30, 0)).unwrap(),
            utc(2026, 3, 8, 8, 30, 0)
        );

        // Fall back: lists and ranges in the hour field run repeated times once.
        let fall_midnight = utc(2026, 11, 1, 4, 0, 0);
        let list = cron("30 1,13 * * *", "America/New_York");
        let first = list.next_after(fall_midnight).unwrap();
        assert_eq!(first, utc(2026, 11, 1, 5, 30, 0));
        assert_eq!(list.next_after(first).unwrap(), utc(2026, 11, 1, 18, 30, 0));
        assert_eq!(
            list.next_after(utc(2026, 11, 1, 18, 30, 0)).unwrap(),
            utc(2026, 11, 2, 6, 30, 0)
        );

        let minutes = cron("0,30 1 * * *", "America/New_York");
        let first = minutes.next_after(fall_midnight).unwrap();
        assert_eq!(first, utc(2026, 11, 1, 5, 0, 0));
        assert_eq!(
            minutes.next_after(first).unwrap(),
            utc(2026, 11, 1, 5, 30, 0)
        );
        assert_eq!(
            minutes.next_after(utc(2026, 11, 1, 5, 30, 0)).unwrap(),
            utc(2026, 11, 2, 6, 0, 0)
        );

        let range = cron("30 1-3 * * *", "America/New_York");
        let first = range.next_after(fall_midnight).unwrap();
        assert_eq!(first, utc(2026, 11, 1, 5, 30, 0));
        assert_eq!(range.next_after(first).unwrap(), utc(2026, 11, 1, 7, 30, 0));
        assert_eq!(
            range.next_after(utc(2026, 11, 1, 7, 30, 0)).unwrap(),
            utc(2026, 11, 1, 8, 30, 0)
        );
    }

    #[test]
    fn wildcard_and_step_patterns_follow_elapsed_time() {
        // Spring forward: 02:00 to 02:59 do not exist, so an every-30-minutes job
        // continues on elapsed time from 01:30 EST to 03:00 EDT.
        let schedule = cron("*/30 * * * *", "America/New_York");
        let before_gap = utc(2026, 3, 8, 6, 30, 0); // 01:30 EST
        assert_eq!(
            schedule.next_after(before_gap).unwrap(),
            utc(2026, 3, 8, 7, 0, 0)
        );

        // Fall back: the repeated hour runs on both passes, every 30 elapsed minutes.
        let fall_midnight = utc(2026, 11, 1, 4, 0, 0);
        assert_eq!(
            preview_cron("*/30 * * * *", "America/New_York", fall_midnight, 4).unwrap(),
            vec![
                utc(2026, 11, 1, 4, 30, 0),
                utc(2026, 11, 1, 5, 0, 0),
                utc(2026, 11, 1, 5, 30, 0),
                utc(2026, 11, 1, 6, 0, 0),
            ]
        );
    }

    #[test]
    fn cron_handles_leap_days() {
        let schedule = cron("0 12 29 2 *", "UTC");
        let now = utc(2026, 1, 1, 0, 0, 0);
        assert_eq!(
            schedule.next_after(now).unwrap(),
            utc(2028, 2, 29, 12, 0, 0)
        );
        assert_eq!(
            preview_cron("0 12 29 2 *", "UTC", now, 3).unwrap(),
            vec![
                utc(2028, 2, 29, 12, 0, 0),
                utc(2032, 2, 29, 12, 0, 0),
                utc(2036, 2, 29, 12, 0, 0),
            ]
        );
    }

    #[test]
    fn preview_returns_requested_times_after_now() {
        let now = utc(2026, 1, 1, 0, 0, 0);
        let times = preview_cron("0 * * * *", "UTC", now, 3).unwrap();
        assert_eq!(
            times,
            vec![
                utc(2026, 1, 1, 1, 0, 0),
                utc(2026, 1, 1, 2, 0, 0),
                utc(2026, 1, 1, 3, 0, 0),
            ]
        );
        assert_eq!(
            preview_cron("0 * * * *", "UTC", now, 0).unwrap(),
            Vec::<DateTime<Utc>>::new()
        );
        assert_eq!(
            preview_cron("0 * * * *", "No/Such", now, 3),
            Err(ScheduleError::InvalidTimezone)
        );
        assert_eq!(
            preview_cron("not a cron", "UTC", now, 3),
            Err(ScheduleError::InvalidCron)
        );
    }

    #[test]
    fn cron_latest_respects_the_base_time() {
        let schedule = cron("0 * * * *", "UTC");
        let base = utc(2026, 1, 1, 5, 30, 0);
        assert_eq!(
            schedule
                .latest_at_or_before(base, utc(2026, 1, 1, 5, 59, 59))
                .unwrap(),
            None
        );
        assert_eq!(
            schedule
                .latest_at_or_before(base, utc(2026, 1, 1, 6, 0, 0))
                .unwrap(),
            Some(utc(2026, 1, 1, 6, 0, 0))
        );
        assert_eq!(
            schedule
                .latest_at_or_before(base, utc(2026, 1, 1, 8, 12, 0))
                .unwrap(),
            Some(utc(2026, 1, 1, 8, 0, 0))
        );
        // Earlier than the base is never returned.
        assert_eq!(
            schedule
                .latest_at_or_before(base, utc(2026, 1, 1, 5, 0, 0))
                .unwrap(),
            None
        );
    }
}
