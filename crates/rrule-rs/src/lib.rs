// rrule-rs: when a service does something again and again, written as a
// recurrence rule of RFC 5545, the RRULE of calendars.
//
// It says what a cron expression cannot: every other week, the last working day
// of the month, ten times and no more. For that a rule needs a start, which a
// cron expression has no use for.
//
// - Rrule: a rule with its start and its time zone, checked when it was read,
//   so a mistake fails the load of the configuration and not the first run
// - Rrule::without: the same rule with some dates left out
// - Rrule::next_after and Rrule::next_times: its times after an instant
//
// The crate only answers when. Waiting for that time, what runs then, and what
// happens when the last run has not ended are the service's business.

use std::collections::BTreeSet;
use std::time::Duration;

use jiff::civil::{Date, DateTime};
use jiff::{Timestamp, tz::TimeZone};
use occur::builder::{Freq, Rule, Until};
use occur::options::{Compat, DtstartPolicy, Options, UntilPolicy};
use occur::sets::{RecurrenceSet, Stamp};

// How far one search goes before it gives up, in periods of the rule that it
// looks at. The calendar repeats itself every 400 years, which are 146,097 days:
// a rule without a COUNT is settled in a fifth of this, also when it has no
// time at all. A COUNT is followed one by one when the rule is read, so this is
// about the highest there can be. Spending all of it takes under a second.
const STEPS: u64 = 1_000_000;

// A recurrence rule that is known to be right and to have at least one time.
#[derive(Debug, Clone)]
pub struct Rrule {
    // The start and the rule, without its COUNT (see last)
    set: RecurrenceSet,
    zone: TimeZone,
    // The last time a COUNT allows. Finding it once here is what keeps
    // next_after fast: a search can jump to any date, but to know how many
    // times there were before it, it would have to go through all of them.
    last: Option<Timestamp>,
    // What without left out: whole days on the clock of the zone, and instants
    days: BTreeSet<Date>,
    times: BTreeSet<Timestamp>,
}

impl Rrule {
    // Reads a rule such as FREQ=WEEKLY;INTERVAL=2;BYDAY=MO, with or without
    // RRULE: before it. The start is a local date and time such as
    // 2026-01-05T02:30:00, and the zone an IANA name such as Europe/Madrid. The
    // error is for the person who wrote them.
    //
    // The start is where the rule begins to count, and what gives it the parts
    // it leaves out, such as the hour. It is only a time of the rule when the
    // rule produces it: a start on a Monday is no run of BYDAY=FR.
    pub fn parse(rule: &str, start: &str, zone: &str) -> Result<Self, String> {
        let zone = occur::tz::lookup(zone).map_err(|_| {
            format!("'{zone}' is not a time zone: write a name such as Europe/Madrid")
        })?;
        let local = local_time(start).ok_or_else(|| {
            format!("the start '{start}' is not a date and time such as 2026-01-05T02:30:00")
        })?;
        let text = rule.trim();
        let wrong = |why: &str| format!("'{text}' is not a recurrence rule: {why}");
        // What the library says, without the name it gives to every error
        let explain = |e: occur::Error| {
            let why = e.to_string();
            wrong(why.strip_prefix("invalid RRULE: ").unwrap_or(&why))
        };

        let rule = Rule::parse_with(text, &options()).map_err(explain)?;
        if rule.freq() == Freq::Secondly {
            return Err(wrong("FREQ=SECONDLY is too often, use MINUTELY or less"));
        }
        // An extension for other calendars (RFC 7529), which no search can
        // prove to be without times
        if rule.rscale().is_some() {
            return Err(wrong("RSCALE and SKIP are not supported"));
        }
        // A date alone could mean that day's times or not
        if matches!(rule.until(), Some(Until::Date(_))) {
            return Err(wrong("UNTIL needs a time too, such as 20261231T235959"));
        }

        let start = Stamp::Zoned(local.into(), zone.clone());
        let mut rrule = Self {
            set: recurrence(&start, without_count(&rule)).map_err(explain)?,
            zone,
            last: None,
            days: BTreeSet::new(),
            times: BTreeSet::new(),
        };
        // Both a rule that never has a time and one whose search gave up
        if !matches!(rrule.search(Timestamp::MIN), Ok(Some(_))) {
            return Err(format!(
                "'{text}' has no time that can be found after its start"
            ));
        }
        if let Some(count) = rule.count() {
            let counted = recurrence(&start, rule).map_err(explain)?;
            let last = counted.nth(u64::from(count) - 1);
            // None: the calendar ends before the count does
            let last = last.map_err(|_| wrong("its COUNT is too high, use UNTIL"))?;
            rrule.last = last.and_then(|last| Timestamp::from_second(last.key()).ok());
        }
        Ok(rrule)
    }

    // The same rule with some of its times left out, the EXDATE of a calendar.
    // Each is a local date (2026-12-25), which leaves out the whole day, or a
    // local date and time (2026-12-25T02:30:00), which leaves out that one. They
    // still count for COUNT, as the RFC has it. One that is no time of the rule
    // changes nothing.
    pub fn without<S: AsRef<str>>(mut self, dates: &[S]) -> Result<Self, String> {
        for text in dates {
            let text = text.as_ref();
            if let Some(day) = local_date(text) {
                self.days.insert(day);
            } else if let Some(time) = local_time(text).and_then(|time| self.instant(time)) {
                self.times.insert(time);
            } else {
                return Err(format!(
                    "'{text}' is not a date such as 2026-12-25, nor a date and time such as \
                     2026-12-25T02:30:00"
                ));
            }
        }
        if self.next_after(Timestamp::MIN).is_none() {
            return Err("the dates left out are all the times of the rule".to_string());
        }
        Ok(self)
    }

    // The first time after an instant, never that instant itself. None: the
    // rule has ended, by its UNTIL, its COUNT or the dates left out.
    pub fn next_after(&self, after: Timestamp) -> Option<Timestamp> {
        let mut from = after;
        loop {
            // An error is a search that gave up, which a rule that parse
            // accepted never needs (see STEPS): it would count as the end.
            let time = self.search(from).ok()??;
            if self.last.is_some_and(|last| time > last) {
                return None;
            }
            let day = time.to_zoned_datetime(self.zone.clone()).date();
            from = if self.days.contains(&day) {
                // On to the next day at once: this one can have 1440 times. The
                // later of the two, because clocks that go back at midnight
                // give a day a second end.
                let tomorrow = self.instant(day.tomorrow().ok()?.at(0, 0, 0, 0))?;
                time.max(tomorrow - Duration::from_nanos(1))
            } else if self.times.contains(&time) {
                time
            } else {
                return Some(time);
            };
        }
    }

    // The next n times after an instant, in order, for example to show them.
    pub fn next_times(&self, after: Timestamp, n: usize) -> Vec<Timestamp> {
        // Each time is looked for after the one before it
        std::iter::successors(self.next_after(after), |last| self.next_after(*last))
            .take(n)
            .collect()
    }

    // The first time of the rule after an instant, without looking at its COUNT
    // and at what was left out. It starts near that instant, not at the start of
    // the rule, so years in between cost nothing.
    fn search(&self, after: Timestamp) -> Result<Option<Timestamp>, occur::Error> {
        // The times are whole seconds, so the first that can be after 10.5 is
        // 11. Before 1970 the seconds are negative and as_second rounds up.
        let second = after.as_second() - i64::from(after.subsec_nanosecond() < 0);
        let end = Timestamp::MAX.as_second();
        let found = self.set.between_keys_limited(second + 1, end, 1)?;
        Ok(found
            .first()
            .and_then(|time| Timestamp::from_second(time.key()).ok()))
    }

    // The instant of a local time, as the rule itself reads it: the first of the
    // two when the clocks go back, and moved past the gap when they go forward.
    fn instant(&self, local: DateTime) -> Option<Timestamp> {
        let zoned = self.zone.to_ambiguous_zoned_datetime(local).compatible();
        Some(zoned.ok()?.timestamp())
    }
}

fn options() -> Options {
    let reading = Compat::strict()
        // The start is a time only when the rule produces it, so COUNT=10 is ten
        // runs that the rule asked for
        .with_dtstart(DtstartPolicy::OnlyIfMatching)
        // UNTIL in the zone of the rule, as people write it, besides the UTC
        // (with a Z) that the RFC asks for
        .with_until(UntilPolicy::LocalInStartZone);
    Options::default()
        .with_step_budget(STEPS)
        .with_compat(reading)
}

fn recurrence(start: &Stamp, rule: Rule) -> Result<RecurrenceSet, occur::Error> {
    RecurrenceSet::from_parts(start.clone(), vec![rule], vec![], vec![], vec![], options())
}

fn without_count(rule: &Rule) -> Rule {
    let text = rule.to_string();
    let parts: Vec<&str> = text
        .split(';')
        .filter(|part| !part.starts_with("COUNT="))
        .collect();
    Rule::parse_with(&parts.join(";"), &options()).expect("a right rule is right without its COUNT")
}

// A local time, with or without its seconds. Read strictly: the parser of jiff
// itself takes 2026-01-05T02:30:00+05:00 and drops the +05:00 in silence.
fn local_time(text: &str) -> Option<DateTime> {
    ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M"]
        .into_iter()
        .find_map(|format| {
            let time = DateTime::strptime(format, text).ok()?;
            // Written back it has to be the same: 26-1-5 is not
            (time.strftime(format).to_string() == text).then_some(time)
        })
}

fn local_date(text: &str) -> Option<Date> {
    let date = Date::strptime("%Y-%m-%d", text).ok()?;
    (date.to_string() == text).then_some(date)
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn madrid(rule: &str, start: &str) -> Rrule {
        Rrule::parse(rule, start, "Europe/Madrid").unwrap()
    }

    fn text(times: &[Timestamp]) -> Vec<String> {
        times.iter().map(Timestamp::to_string).collect()
    }

    // The local dates of the first n times in New York, where the examples of
    // the RFC are
    fn new_york(rule: &str, start: &str, n: usize) -> Vec<String> {
        let rrule = Rrule::parse(rule, start, "America/New_York").unwrap();
        let times = rrule.next_times(Timestamp::MIN, n);
        times
            .iter()
            .map(|time| {
                let local = time.to_zoned_datetime(rrule.zone.clone());
                // Always at the hour of the start, in winter and in summer
                assert_eq!(local.hour(), 9);
                local.date().to_string()
            })
            .collect()
    }

    // The examples of RFC 5545, section 3.8.5.3, with the dates it lists

    #[test]
    fn a_count_is_how_many_times_there_are() {
        let days = new_york("FREQ=DAILY;COUNT=10", "1997-09-02T09:00:00", 20);
        assert_eq!(days.len(), 10);
        assert_eq!(days[0], "1997-09-02");
        assert_eq!(days[9], "1997-09-11");
    }

    #[test]
    fn until_is_the_last_moment_a_time_can_have() {
        let rule = "FREQ=DAILY;UNTIL=19971224T000000Z";
        let days = new_york(rule, "1997-09-02T09:00:00", 200);
        assert_eq!(days.len(), 113);
        assert_eq!(days[112], "1997-12-23");
        // In the zone of the rule without the Z, that moment included
        let rule = "FREQ=DAILY;UNTIL=19970904T090000";
        assert_eq!(new_york(rule, "1997-09-02T09:00:00", 200).len(), 3);
    }

    #[test]
    fn every_other_week_depends_on_the_day_a_week_starts() {
        let start = "1997-08-05T09:00:00";
        assert_eq!(
            new_york(
                "FREQ=WEEKLY;INTERVAL=2;COUNT=4;BYDAY=TU,SU;WKST=MO",
                start,
                9
            ),
            ["1997-08-05", "1997-08-10", "1997-08-19", "1997-08-24"]
        );
        assert_eq!(
            new_york(
                "FREQ=WEEKLY;INTERVAL=2;COUNT=4;BYDAY=TU,SU;WKST=SU",
                start,
                9
            ),
            ["1997-08-05", "1997-08-17", "1997-08-19", "1997-08-31"]
        );
    }

    #[test]
    fn the_start_is_a_time_only_when_the_rule_says_so() {
        // 1997-09-02 is a Tuesday, and no Friday 13th
        assert_eq!(
            new_york(
                "FREQ=MONTHLY;BYDAY=FR;BYMONTHDAY=13",
                "1997-09-02T09:00:00",
                5
            ),
            [
                "1998-02-13",
                "1998-03-13",
                "1998-11-13",
                "1999-08-13",
                "2000-10-13"
            ]
        );
        // So a count only counts what the rule asked for
        assert_eq!(
            new_york("FREQ=WEEKLY;BYDAY=FR;COUNT=2", "1997-09-02T09:00:00", 5),
            ["1997-09-05", "1997-09-12"]
        );
    }

    #[test]
    fn the_last_days_of_the_month() {
        let start = "2026-01-01T09:00:00";
        // The last working day
        assert_eq!(
            new_york("FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1", start, 5),
            [
                "2026-01-30",
                "2026-02-27",
                "2026-03-31",
                "2026-04-30",
                "2026-05-29"
            ]
        );
        // The last Friday
        assert_eq!(
            new_york("FREQ=MONTHLY;BYDAY=-1FR", start, 3),
            ["2026-01-30", "2026-02-27", "2026-03-27"]
        );
        // The last day, whichever it is
        assert_eq!(
            new_york("FREQ=MONTHLY;BYMONTHDAY=-1", start, 3),
            ["2026-01-31", "2026-02-28", "2026-03-31"]
        );
    }

    #[test]
    fn the_31st_skips_the_months_without_one() {
        // Yearly too: a day of the month without a month is that of every month
        for rule in ["FREQ=MONTHLY;BYMONTHDAY=31", "FREQ=YEARLY;BYMONTHDAY=31"] {
            assert_eq!(
                new_york(rule, "2026-01-01T09:00:00", 4),
                ["2026-01-31", "2026-03-31", "2026-05-31", "2026-07-31"]
            );
        }
    }

    #[test]
    fn the_29th_of_february_only_in_leap_years() {
        let rule = "FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=29";
        assert_eq!(
            new_york(rule, "2026-01-01T09:00:00", 2),
            ["2028-02-29", "2032-02-29"]
        );
        // 2100 is none, so there are eight years to jump over
        let next = madrid(rule, "2026-01-01T09:00:00").next_after(at("2096-03-01T00:00:00Z"));
        assert_eq!(next, Some(at("2104-02-29T08:00:00Z")));
    }

    // 2027-03-28: at 02:00 the clocks go to 03:00
    #[test]
    fn an_hour_that_does_not_exist() {
        let after = at("2027-03-27T12:00:00Z");
        // Moved by the hour that is missing: 02:30 becomes 03:30
        assert_eq!(
            text(&madrid("FREQ=DAILY", "2027-01-01T02:30:00").next_times(after, 2)),
            ["2027-03-28T01:30:00Z", "2027-03-29T00:30:00Z"]
        );
        // Together with one that is at 03:30 anyway it is a single run
        assert_eq!(
            text(&madrid("FREQ=DAILY;BYHOUR=2,3", "2027-01-01T02:30:00").next_times(after, 2)),
            ["2027-03-28T01:30:00Z", "2027-03-29T00:30:00Z"]
        );
        // From 01:30 to 03:00, which is half an hour later
        let half_hours = madrid("FREQ=MINUTELY;INTERVAL=30", "2027-01-01T00:00:00");
        assert_eq!(
            text(&half_hours.next_times(at("2027-03-28T00:00:00Z"), 3)),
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
            text(
                &madrid("FREQ=DAILY", "2027-01-01T02:30:00")
                    .next_times(at("2027-10-30T12:00:00Z"), 2)
            ),
            ["2027-10-31T00:30:00Z", "2027-11-01T01:30:00Z"]
        );
        // Also a rule that repeats all day: nothing in the second hour, from
        // 02:30 the first time to 03:00
        let half_hours = madrid("FREQ=MINUTELY;INTERVAL=30", "2027-01-01T00:00:00");
        assert_eq!(
            text(&half_hours.next_times(at("2027-10-30T23:30:00Z"), 3)),
            [
                "2027-10-31T00:00:00Z",
                "2027-10-31T00:30:00Z",
                "2027-10-31T02:00:00Z"
            ]
        );
        // In UTC no hour is ever repeated
        let utc = Rrule::parse("FREQ=MINUTELY;INTERVAL=30", "2027-01-01T00:00", "UTC").unwrap();
        assert_eq!(
            text(&utc.next_times(at("2027-10-31T00:30:00Z"), 2)),
            ["2027-10-31T01:00:00Z", "2027-10-31T01:30:00Z"]
        );
    }

    // A service asks again from whatever moment it wakes up at, so every moment
    // around a change has to lead to the same list of times
    #[test]
    fn the_times_do_not_depend_on_when_they_are_asked_for() {
        for rule in [
            "FREQ=DAILY",
            "FREQ=DAILY;BYHOUR=2,3,4",
            "FREQ=HOURLY",
            "FREQ=MINUTELY;INTERVAL=20",
            "FREQ=HOURLY;INTERVAL=5;COUNT=600",
        ] {
            let rrule = madrid(rule, "2027-01-01T02:30:00");
            for start in ["2027-03-27T00:00:00Z", "2027-10-30T00:00:00Z"] {
                let start = at(start);
                let list = rrule.next_times(start, 200);
                assert!(list.windows(2).all(|pair| pair[0] < pair[1]));
                for minutes in (0..48 * 60).step_by(5) {
                    let now = start + Duration::from_secs(minutes * 60);
                    let next = list.iter().find(|time| **time > now).copied();
                    assert_eq!(rrule.next_after(now), next, "{rule} {now}");
                }
            }
        }
    }

    // The end of a count is worked out once, when the rule is read. It has to be
    // where counting one by one ends.
    #[test]
    fn a_count_ends_where_counting_one_by_one_does() {
        for rule in [
            "FREQ=MINUTELY;INTERVAL=17",
            "FREQ=HOURLY",
            "FREQ=DAILY;BYHOUR=1,2,3",
            "FREQ=WEEKLY;BYDAY=SU",
            "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1",
        ] {
            let endless = madrid(rule, "2026-10-20T02:30:00");
            for count in [1, 2, 150, 700] {
                let counted = madrid(&format!("{rule};COUNT={count}"), "2026-10-20T02:30:00");
                let times = counted.next_times(Timestamp::MIN, 1000);
                assert_eq!(times, endless.next_times(Timestamp::MIN, count), "{rule}");
            }
        }
        // More than fit before the calendar ends, in the year 9999
        let rule = madrid("FREQ=YEARLY;COUNT=9000", "2026-01-01T00:00:00");
        assert_eq!(rule.last, None);
        assert!(rule.next_after(at("9000-01-01T00:00:00Z")).is_some());
    }

    #[test]
    fn a_time_is_always_after_the_instant_asked_for() {
        let rule = Rrule::parse("RRULE:FREQ=DAILY", "1969-12-01T00:00:00", "UTC").unwrap();
        for (after, next) in [
            ("2026-03-01T00:00:00Z", "2026-03-02T00:00:00Z"),
            ("2026-02-28T23:59:59.9Z", "2026-03-01T00:00:00Z"),
            ("2026-03-01T00:00:00.1Z", "2026-03-02T00:00:00Z"),
            // The second 0 of the clock, asked for from just before it
            ("1969-12-31T23:59:59.5Z", "1970-01-01T00:00:00Z"),
        ] {
            assert_eq!(rule.next_after(at(after)), Some(at(next)), "{after}");
        }
        assert_eq!(rule.next_after(Timestamp::MAX), None);
        assert!(rule.next_times(Timestamp::MAX, 3).is_empty());
    }

    // Twenty years of minutes are ten million times. Going through them would
    // take seconds for each question, and there are a hundred here.
    #[test]
    fn a_start_many_years_ago_costs_nothing() {
        for rule in ["FREQ=MINUTELY", "FREQ=HOURLY;COUNT=200000"] {
            let rrule = madrid(rule, "2006-12-30T00:00:00");
            let begun = Instant::now();
            let times = rrule.next_times(at("2026-12-30T00:00:00Z"), 100);
            let took = begun.elapsed();
            assert_eq!(times.len(), 100);
            assert!(took < Duration::from_secs(5), "{rule}: {took:?}");
        }
    }

    #[test]
    fn some_dates_are_left_out() {
        let daily = madrid("FREQ=DAILY;COUNT=5", "2026-12-23T02:30:00");
        // A whole day, one time, and one that is no time of the rule
        let some = ["2026-12-25", "2026-12-26T02:30:00", "2026-12-27T04:00"];
        assert_eq!(
            text(
                &daily
                    .clone()
                    .without(&some)
                    .unwrap()
                    .next_times(Timestamp::MIN, 9)
            ),
            [
                "2026-12-23T01:30:00Z",
                "2026-12-24T01:30:00Z",
                "2026-12-27T01:30:00Z"
            ]
        );
        // Nothing is left
        let days = [
            "2026-12-23",
            "2026-12-24",
            "2026-12-25",
            "2026-12-26",
            "2026-12-27",
        ];
        let error = daily.clone().without(&days).unwrap_err();
        assert!(error.contains("all the times"), "{error}");
        for wrong in ["christmas", "2026-12-25T02:30:00Z", "26-12-25", "20261225"] {
            let error = daily.clone().without(&[wrong]).unwrap_err();
            assert!(
                error.contains(&format!("'{wrong}' is not a date")),
                "{error}"
            );
        }
        // A time that was moved by the clocks is left out as it is written
        let rule = madrid("FREQ=DAILY", "2027-03-28T02:30:00");
        let rule = rule.without(&["2027-03-28T02:30:00"]).unwrap();
        let next = rule.next_after(Timestamp::MIN);
        assert_eq!(next, Some(at("2027-03-29T00:30:00Z")));
        // A day of a rule that runs every minute
        let rule = madrid("FREQ=MINUTELY", "2026-12-24T00:00:00");
        let rule = rule.without(&["2026-12-25".to_string()]).unwrap();
        assert_eq!(
            rule.next_after(at("2026-12-24T22:59:00Z")),
            Some(at("2026-12-25T23:00:00Z"))
        );
    }

    #[test]
    fn what_is_wrong_is_refused_with_a_reason() {
        let start = "2026-01-05T02:30:00";
        for (rule, why) in [
            ("", "is empty"),
            ("BYDAY=MO", "FREQ is required"),
            ("FREQ=DAILY;BYHOUR=25", "BYHOUR: value '25' out of range"),
            (
                "FREQ=DAILY;COUNT=2;UNTIL=20270101T000000Z",
                "UNTIL and COUNT",
            ),
            ("FREQ=DAILY;UNTIL=20270101", "UNTIL needs a time too"),
            ("FREQ=SECONDLY", "FREQ=SECONDLY is too often"),
            ("RSCALE=HEBREW;FREQ=YEARLY", "RSCALE and SKIP"),
            (
                "FREQ=DAILY\nEXDATE:20270101T000000",
                "is not a recurrence rule",
            ),
        ] {
            let error = Rrule::parse(rule, start, "UTC").unwrap_err();
            assert!(error.contains(why), "{rule}: {error}");
        }
        for wrong in [
            "2026-01-05",
            "2026-01-05T02:30:00+01:00",
            "26-01-05T02:30:00",
            "now",
        ] {
            let error = Rrule::parse("FREQ=DAILY", wrong, "UTC").unwrap_err();
            assert!(error.contains(&format!("the start '{wrong}'")), "{error}");
        }
        for wrong in ["Mars/Base", ""] {
            let error = Rrule::parse("FREQ=DAILY", start, wrong).unwrap_err();
            assert!(error.contains("is not a time zone"), "{error}");
        }
    }

    // Also the ones that would make a search go on for ever
    #[test]
    fn a_rule_without_any_time_is_refused_soon() {
        let begun = Instant::now();
        for (rule, why) in [
            ("FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30", "has no time"),
            ("FREQ=DAILY;UNTIL=20250101T000000Z", "has no time"),
            ("FREQ=HOURLY;INTERVAL=24;BYHOUR=7", "has no time"),
            ("FREQ=DAILY;INTERVAL=7;BYDAY=FR", "has no time"),
            (
                "FREQ=MINUTELY;INTERVAL=7;BYMONTH=2;BYMONTHDAY=30",
                "has no time",
            ),
            ("FREQ=MINUTELY;COUNT=4000000000", "COUNT is too high"),
        ] {
            let error = Rrule::parse(rule, "2026-01-05T02:30:00", "UTC").unwrap_err();
            assert!(error.contains(why), "{rule}: {error}");
        }
        let took = begun.elapsed();
        assert!(took < Duration::from_secs(60), "{took:?}");
    }

    // A service keeps its schedules in a state that several tasks read
    #[test]
    fn a_rule_can_be_shared_between_tasks() {
        fn shared<T: Send + Sync + 'static>(_: &T) {}
        shared(&madrid("FREQ=DAILY", "2026-01-05T02:30:00"));
    }
}
