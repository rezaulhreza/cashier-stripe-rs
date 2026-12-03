//! Conversion between UTC instants and the naive timestamps of the database.
//!
//! The columns hold timestamps without time zone. The store writes and reads
//! them as local times in its configured time zone.

use chrono::{
    DateTime, Duration, LocalResult, NaiveDateTime, SubsecRound, TimeZone, Timelike, Utc,
};
use chrono_tz::Tz;

/// The longest gap that a time zone change leaves in local time. A change of
/// a whole day has happened, so two days leaves a margin.
const LONGEST_GAP_MINUTES: i64 = 2 * 24 * 60;

/// The local time of `at` in `zone`, with whole seconds, for writing.
pub(crate) fn to_naive(at: DateTime<Utc>, zone: Tz) -> NaiveDateTime {
    at.trunc_subsecs(0).with_timezone(&zone).naive_local()
}

/// The local time of `at` in `zone`, with its fraction, for comparing.
pub(crate) fn to_naive_exact(at: DateTime<Utc>, zone: Tz) -> NaiveDateTime {
    at.with_timezone(&zone).naive_local()
}

/// The instant that the local time `naive` names in `zone`.
///
/// A local time that occurs twice, when clocks go back, names the earlier
/// instant. A local time that does not occur, when clocks go forward, names
/// the instant at which the gap ends.
pub(crate) fn from_naive(naive: NaiveDateTime, zone: Tz) -> DateTime<Utc> {
    match zone.from_local_datetime(&naive) {
        LocalResult::Single(at) => at.with_timezone(&Utc),
        LocalResult::Ambiguous(earlier, later) => earlier.min(later).with_timezone(&Utc),
        LocalResult::None => after_gap(naive, zone),
    }
}

/// The first instant after the gap that contains `naive`. Changes of time
/// zone happen on whole minutes, so the first valid whole minute after
/// `naive` ends the gap.
fn after_gap(naive: NaiveDateTime, zone: Tz) -> DateTime<Utc> {
    let start = naive
        .with_second(0)
        .and_then(|minute| minute.with_nanosecond(0))
        .unwrap_or(naive);
    for minutes in 1..=LONGEST_GAP_MINUTES {
        let candidate = start + Duration::minutes(minutes);
        if let Some(at) = zone.from_local_datetime(&candidate).earliest() {
            return at.with_timezone(&Utc);
        }
    }
    // No zone has a gap this long. Reading the time as UTC keeps a value.
    naive.and_utc()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use chrono_tz::Europe::London;

    fn naive(y: i32, m: u32, d: u32, h: u32, min: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d)
            .and_then(|date| date.and_hms_opt(h, min, 0))
            .unwrap_or_default()
    }

    fn utc(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Utc> {
        naive(y, m, d, h, min).and_utc()
    }

    #[test]
    fn summer_time_is_written_and_read_in_the_zone() {
        assert_eq!(
            to_naive(utc(2026, 7, 1, 12, 0), London),
            naive(2026, 7, 1, 13, 0)
        );
        assert_eq!(
            from_naive(naive(2026, 7, 1, 13, 0), London),
            utc(2026, 7, 1, 12, 0)
        );
    }

    #[test]
    fn ambiguous_time_reads_as_the_earlier_instant() {
        // Clocks go back from 02:00 BST to 01:00 GMT on 25 October 2026.
        assert_eq!(
            from_naive(naive(2026, 10, 25, 1, 30), London),
            utc(2026, 10, 25, 0, 30)
        );
    }

    #[test]
    fn time_in_a_gap_reads_as_the_end_of_the_gap() {
        // Clocks go forward from 01:00 GMT to 02:00 BST on 29 March 2026.
        assert_eq!(
            from_naive(naive(2026, 3, 29, 1, 30), London),
            utc(2026, 3, 29, 1, 0)
        );
    }

    #[test]
    fn writing_drops_the_fraction_of_a_second() {
        let at = utc(2026, 1, 2, 3, 4) + Duration::milliseconds(700);
        assert_eq!(to_naive(at, Tz::UTC), naive(2026, 1, 2, 3, 4));
    }
}
