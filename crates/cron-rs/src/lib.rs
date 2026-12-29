// cron-rs: when a service does something again and again, written as a cron
// expression in its configuration.
//
// - Cron: an expression that was checked when it was read, so a mistake fails
//   the load of the configuration and not the first run
// - Cron::next_after and Cron::next_times: its times after an instant, in UTC
//   or in a time zone
// - Cron::next_in: how long to sleep until the next one, in UTC
// - zone: a time zone by its name, with the feature "zones"
//
// The crate only answers when. Waiting for that time, what runs then, and what
// happens when the last run has not ended are the service's business.

use std::fmt;
use std::time::Duration;

use croner::parser::{CronParser, FixedTimeRule, Seconds, Year};
use jiff::{Timestamp, tz::TimeZone};
use serde::{Deserialize, Serialize};

// The fields of an expression and what each one takes, for the errors. An
// expression of 5 fields starts at the second of these.
const FIELDS: [(&str, &str); 6] = [
    ("second", "0-59"),
    ("minute", "0-59"),
    ("hour", "0-23"),
    ("day of the month", "1-31 or L"),
    ("month", "1-12 or JAN-DEC"),
    ("day of the week", "0-7 or SUN-SAT"),
];

// A cron expression that is known to be right: the only ways to get one are
// Cron::parse and reading it with serde, which goes through it too.
//
// `try_from` and `into` make serde read and write it as its text, so a struct of
// the configuration holds a Cron where it would hold a String.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Cron {
    // As it was written, without the spaces around it
    text: String,
    cron: croner::Cron,
}

impl Cron {
    // Reads an expression of 5 fields, or of 6 with the seconds first. The
    // error says which field is wrong, for the person who wrote it.
    pub fn parse(expression: &str) -> Result<Self, String> {
        let text = expression.trim();
        let fields: Vec<&str> = text.split_whitespace().collect();
        // A name such as @daily is an expression on its own
        let is_name = fields.len() == 1 && text.starts_with('@');
        if !is_name && !(5..=6).contains(&fields.len()) {
            return Err(format!(
                "'{text}' is not a cron expression: it has {} fields, and needs 5 (minute, hour, \
                 day of the month, month, day of the week), or 6 with the seconds first",
                fields.len()
            ));
        }
        let cron = parser().parse(text).map_err(|e| {
            let why = wrong_field(&fields).unwrap_or_else(|| e.to_string());
            format!("'{text}' is not a cron expression: {why}")
        })?;
        // The 30th of February is well written and never comes. Looked for from
        // a fixed date, so the answer is the same every day: the calendar
        // repeats itself every 400 years, and the search goes on for 3000.
        let start = Timestamp::UNIX_EPOCH.to_zoned_datetime(TimeZone::UTC);
        if cron.find_next_occurrence(&start, false).is_err() {
            return Err(format!(
                "'{text}' never has a time: no such day of the month exists in its months"
            ));
        }
        Ok(Self {
            text: text.to_string(),
            cron,
        })
    }

    // The expression as it was written.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    // The first time after an instant, never that instant itself. The fields
    // are read on the clock of the zone, and the answer is an instant, which is
    // the same everywhere. None: there is none before the year 5000.
    pub fn next_after(&self, after: Timestamp, zone: &TimeZone) -> Option<Timestamp> {
        let after = after.to_zoned_datetime(zone.clone());
        let next = self.cron.find_next_occurrence(&after, false).ok()?;
        Some(next.timestamp())
    }

    // The next n times after an instant, in order, for example to show them.
    pub fn next_times(&self, after: Timestamp, zone: &TimeZone, n: usize) -> Vec<Timestamp> {
        // Each time is looked for after the one before it
        std::iter::successors(self.next_after(after, zone), |last| {
            self.next_after(*last, zone)
        })
        .take(n)
        .collect()
    }

    // How long from now until the next time, in UTC: what a loop sleeps.
    // Containers run in UTC, and there hours never move with the season.
    pub fn next_in(&self) -> Option<Duration> {
        self.wait(Timestamp::now())
    }

    fn wait(&self, now: Timestamp) -> Option<Duration> {
        let next = self.next_after(now, &TimeZone::UTC)?;
        // Never negative, since the next time is after now
        Some(next.duration_since(now).unsigned_abs())
    }
}

impl fmt::Display for Cron {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

// The two conversions serde goes through
impl TryFrom<String> for Cron {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        Self::parse(&text)
    }
}

impl From<Cron> for String {
    fn from(cron: Cron) -> Self {
        cron.text
    }
}

// A time zone by its IANA name, such as Europe/Madrid. The names come from the
// database compiled into the service, never from the machine's: a container
// often has none, and two machines could disagree about a date.
#[cfg(feature = "zones")]
pub fn zone(name: &str) -> Result<TimeZone, String> {
    jiff::tz::TimeZoneDatabase::bundled()
        .get(name)
        .map_err(|_| format!("'{name}' is not a time zone: write a name such as Europe/Madrid"))
}

fn parser() -> CronParser {
    CronParser::builder()
        .seconds(Seconds::Optional)
        // A seventh field with the year is an extension few other tools know
        .year(Year::Disallowed)
        // What counts as an exact time when the clocks change: every expression
        // without * or / in its second, minute and hour. By default a list
        // would not, and 0 2,14 * * * would run twice in the night that repeats
        // the hour and not at all in the one that skips it.
        .fixed_time_rule(FixedTimeRule::NoWildcard)
        .build()
}

// Which field of an expression is wrong: the first that fails on its own, with
// all the others open. None for a name such as @daily, which has no fields.
fn wrong_field(fields: &[&str]) -> Option<String> {
    let known = FIELDS.get(FIELDS.len().checked_sub(fields.len())?..)?;
    let mut open = vec!["*"; fields.len()];
    for (i, (name, takes)) in known.iter().enumerate() {
        open[i] = fields[i];
        if parser().parse(&open.join(" ")).is_err() && fields.len() > 1 {
            return Some(format!(
                "the {name} '{}' is wrong, it takes {takes}, or * for all",
                fields[i]
            ));
        }
        open[i] = "*";
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn cron(expression: &str) -> Cron {
        Cron::parse(expression).unwrap()
    }

    // The next n times as text, which is easier to read when a test fails
    fn times(expression: &str, after: &str, zone: &TimeZone, n: usize) -> Vec<String> {
        let times = cron(expression).next_times(at(after), zone, n);
        times.iter().map(Timestamp::to_string).collect()
    }

    #[test]
    fn five_fields_or_six_with_the_seconds_first() {
        let utc = TimeZone::UTC;
        assert_eq!(
            times("30 8 * * *", "2026-03-01T08:59:30Z", &utc, 2),
            ["2026-03-02T08:30:00Z", "2026-03-03T08:30:00Z"]
        );
        assert_eq!(
            times("*/45 * * * * *", "2026-03-01T08:59:30Z", &utc, 3),
            [
                "2026-03-01T08:59:45Z",
                "2026-03-01T09:00:00Z",
                "2026-03-01T09:00:45Z"
            ]
        );
        assert_eq!(
            times("@daily", "2026-03-01T08:59:30Z", &utc, 1),
            ["2026-03-02T00:00:00Z"]
        );
    }

    // As in every cron: with a day of the month and a day of the week, either
    // one is enough
    #[test]
    fn two_kinds_of_day_add_up() {
        assert_eq!(
            times("0 0 13 * FRI", "2026-03-01T00:00:00Z", &TimeZone::UTC, 3),
            [
                "2026-03-06T00:00:00Z",
                "2026-03-13T00:00:00Z",
                "2026-03-20T00:00:00Z"
            ]
        );
    }

    #[test]
    fn the_last_day_and_the_last_friday_of_the_month() {
        for (expression, next) in [
            ("0 0 L * *", "2026-02-28T00:00:00Z"),
            ("0 0 * * FRI#L", "2026-02-27T00:00:00Z"),
            ("0 0 * * MON#1", "2026-03-02T00:00:00Z"),
        ] {
            let after = "2026-02-10T00:00:00Z";
            assert_eq!(times(expression, after, &TimeZone::UTC, 1), [next]);
        }
    }

    #[test]
    fn a_leap_day_is_found_years_away() {
        assert_eq!(
            times("0 0 29 2 *", "2096-03-01T00:00:00Z", &TimeZone::UTC, 1),
            ["2104-02-29T00:00:00Z"]
        );
    }

    #[test]
    fn a_time_is_always_after_the_instant_asked_for() {
        let utc = TimeZone::UTC;
        // The very second is not after itself, and a fraction before it is
        for (after, next) in [
            ("2026-03-01T09:00:00Z", "2026-03-02T09:00:00Z"),
            ("2026-03-01T08:59:59.9Z", "2026-03-01T09:00:00Z"),
            ("2026-03-01T09:00:00.1Z", "2026-03-02T09:00:00Z"),
        ] {
            assert_eq!(times("0 9 * * *", after, &utc, 1), [next], "{after}");
        }
        assert_eq!(cron("0 9 * * *").next_after(Timestamp::MAX, &utc), None);
        assert!(
            cron("0 9 * * *")
                .next_times(Timestamp::MAX, &utc, 3)
                .is_empty()
        );
    }

    #[test]
    fn the_wait_is_counted_in_utc() {
        let now = at("2026-03-01T08:59:30Z");
        let wait = |expression| cron(expression).wait(now).unwrap().as_secs();
        assert_eq!(wait("0 9 * * *"), 30);
        assert_eq!(wait("*/45 * * * * *"), 15);
        assert_eq!(wait("30 8 * * *"), 23 * 3600 + 30 * 60 + 30);
        assert_eq!(cron("0 9 * * *").wait(Timestamp::MAX), None);
        // The real clock: every second, so never more than one away
        assert!(cron("* * * * * *").next_in().unwrap() <= Duration::from_secs(1));
    }

    #[test]
    fn an_error_names_the_field_that_is_wrong() {
        for (expression, why) in [
            ("61 * * * *", "the minute '61' is wrong, it takes 0-59"),
            ("*/0 * * * *", "the minute '*/0' is wrong"),
            ("0 24 * * *", "the hour '24' is wrong, it takes 0-23"),
            ("60 0 0 * * *", "the second '60' is wrong"),
            ("0 0 * FOO *", "the month 'FOO' is wrong"),
            ("0 0 * * MON-", "the day of the week 'MON-' is wrong"),
            ("every day", "it has 2 fields, and needs 5"),
            ("0 0 * * * * 2027", "it has 7 fields"),
            ("", "it has 0 fields"),
            ("@reboot", "it is an event, not a time"),
            ("@never", "'@never' is not a cron expression"),
        ] {
            let error = Cron::parse(expression).unwrap_err();
            assert!(error.contains(why), "{expression}: {error}");
        }
    }

    #[test]
    fn an_expression_without_any_time_is_refused() {
        for expression in ["0 0 30 2 *", "0 0 31 4,6 *"] {
            let error = Cron::parse(expression).unwrap_err();
            assert!(error.contains("never has a time"), "{error}");
        }
    }

    #[test]
    fn it_is_read_and_written_as_its_text() {
        let read: Cron = serde_json::from_str(r#"" 0 9 * * MON ""#).unwrap();
        assert_eq!(read, cron("0 9 * * MON"));
        assert_eq!(read.as_str(), "0 9 * * MON");
        assert_eq!(read.to_string(), "0 9 * * MON");
        assert_eq!(serde_json::to_string(&read).unwrap(), r#""0 9 * * MON""#);
        // A mistake fails the load, with the same words
        let error = serde_json::from_str::<Cron>(r#""0 25 * * *""#).unwrap_err();
        assert!(error.to_string().contains("the hour '25'"), "{error}");
    }

    // Only with the time zone database: in UTC the clocks never change
    #[cfg(feature = "zones")]
    mod zones {
        use super::*;

        fn madrid() -> TimeZone {
            zone("Europe/Madrid").unwrap()
        }

        #[test]
        fn a_zone_is_found_by_its_name() {
            assert_eq!(zone("UTC").unwrap(), TimeZone::UTC);
            assert_eq!(
                times("0 9 * * *", "2026-07-01T00:00:00Z", &madrid(), 1),
                ["2026-07-01T07:00:00Z"]
            );
            for name in ["Mars/Base", ""] {
                let error = zone(name).unwrap_err();
                assert!(error.contains("is not a time zone"), "{error}");
            }
        }

        // 2027-03-28: at 02:00 the clocks go to 03:00
        #[test]
        fn an_hour_that_does_not_exist() {
            // At 03:00, the first moment there is
            assert_eq!(
                times("30 2 * * *", "2027-03-27T12:00:00Z", &madrid(), 2),
                ["2027-03-28T01:00:00Z", "2027-03-29T00:30:00Z"]
            );
            // Several times in it become one run
            assert_eq!(
                times("0,30 2 * * *", "2027-03-27T12:00:00Z", &madrid(), 2),
                ["2027-03-28T01:00:00Z", "2027-03-29T00:00:00Z"]
            );
            // An interval only in that hour has nothing left of it
            assert_eq!(
                times("*/20 2 * * *", "2027-03-27T12:00:00Z", &madrid(), 1),
                ["2027-03-29T00:00:00Z"]
            );
            // From 01:30 to 03:00, which is half an hour later
            assert_eq!(
                times("*/30 * * * *", "2027-03-28T00:00:00Z", &madrid(), 3),
                [
                    "2027-03-28T00:30:00Z",
                    "2027-03-28T01:00:00Z",
                    "2027-03-28T01:30:00Z"
                ]
            );
        }

        // 2027-10-31: at 03:00 the clocks go back to 02:00
        #[test]
        fn an_hour_that_happens_twice() {
            // Once, the first time
            assert_eq!(
                times("30 2 * * *", "2027-10-30T12:00:00Z", &madrid(), 2),
                ["2027-10-31T00:30:00Z", "2027-11-01T01:30:00Z"]
            );
            // A list of hours too
            assert_eq!(
                times("0 2,14 * * *", "2027-10-30T12:00:00Z", &madrid(), 2),
                ["2027-10-31T00:00:00Z", "2027-10-31T13:00:00Z"]
            );
            // In both hours
            assert_eq!(
                times("*/30 * * * *", "2027-10-30T23:30:00Z", &madrid(), 5),
                [
                    "2027-10-31T00:00:00Z",
                    "2027-10-31T00:30:00Z",
                    "2027-10-31T01:00:00Z",
                    "2027-10-31T01:30:00Z",
                    "2027-10-31T02:00:00Z"
                ]
            );
        }

        // A service asks again from whatever moment it wakes up at, so every
        // moment around a change has to lead to the same list of times
        #[test]
        fn the_times_do_not_depend_on_when_they_are_asked_for() {
            let zone = madrid();
            for expression in [
                "30 2 * * *",
                "0 3 * * *",
                "0,30 2 * * *",
                "0 2,14 * * *",
                "*/30 * * * *",
                "*/20 2 * * *",
                "15 * * * *",
            ] {
                for start in ["2027-03-27T00:00:00Z", "2027-10-30T00:00:00Z"] {
                    let cron = cron(expression);
                    let start = at(start);
                    let list = cron.next_times(start, &zone, 150);
                    assert!(list.windows(2).all(|pair| pair[0] < pair[1]));
                    for minutes in (0..48 * 60).step_by(5) {
                        let now = start + Duration::from_secs(minutes * 60);
                        let next = list.iter().find(|time| **time > now).copied();
                        assert_eq!(cron.next_after(now, &zone), next, "{expression} {now}");
                    }
                }
            }
        }
    }
}
