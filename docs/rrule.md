# Rrule

How a service uses the `rrule-rs` crate: reading a recurrence rule from its configuration, finding when
it runs next, leaving dates out, and what happens on the two days of the year when the clocks change.

- [Depending on the crate](#depending-on-the-crate)
- [Reading a rule](#reading-a-rule)
- [Writing a rule](#writing-a-rule)
- [The start and the end](#the-start-and-the-end)
- [The next times](#the-next-times)
- [Dates left out](#dates-left-out)
- [When the clocks change](#when-the-clocks-change)

---

## Depending on the crate

A service names a release tag of this repository in its `Cargo.toml`, never a branch.

```toml
rrule-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.9.0" }
```

The times are those of `jiff`, which a service that names them keeps as its own dependency, version 1.
The time zone database is compiled in, so nothing has to be installed on the machine for it.

---

## Reading a rule

A rule is read together with its start and its time zone, when the configuration loads.

```rust
use rrule_rs::Rrule;

let schedule = Rrule::parse(
    "FREQ=WEEKLY;INTERVAL=2;BYDAY=MO",
    "2026-01-05T02:30:00",
    "Europe/Madrid",
)?;
```

| Argument | What it is |
|---|---|
| Rule | An `RRULE` of RFC 5545, with or without `RRULE:` before it |
| Start | A local date and time, without an offset; the seconds can be left out |
| Zone | An IANA name such as `Europe/Madrid`, or `UTC` |

The error is a text for the person who wrote them. These are refused too, although the RFC knows them:

- **`FREQ=SECONDLY`**: no service has work to do that often
- **A rule that never has a time**, such as the 30th of February, or an `UNTIL` before the start
- **A `COUNT` of about a million or more**: it is followed to its end once, here; use `UNTIL` instead
- **`UNTIL` with only a date**, which does not say whether that day still counts
- **`RSCALE` and `SKIP`**, an extension for other calendars

No rule can keep a service busy: the search stops after a fixed number of steps, in under a second.

---

## Writing a rule

A rule is a list of parts separated by semicolons, and says what a cron expression cannot.

| Rule | When |
|---|---|
| `FREQ=WEEKLY;INTERVAL=2;BYDAY=MO` | Every other Monday |
| `FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1` | The last working day of the month |
| `FREQ=MONTHLY;BYDAY=-1FR` | The last Friday of the month |
| `FREQ=MONTHLY;BYMONTHDAY=-1` | The last day of the month |
| `FREQ=MONTHLY;BYMONTHDAY=31` | The 31st, only in the months that have one |
| `FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=29` | The 29th of February, only in leap years |
| `FREQ=DAILY;BYHOUR=2,14;BYMINUTE=30` | At 02:30 and at 14:30 |

A day of the month without a month is that day of every month, in a yearly rule too.

---

## The start and the end

The start is where the rule begins to count, and what gives it the parts that it leaves out.

`FREQ=DAILY` from `2026-01-05T02:30:00` runs at 02:30, and every other week is counted from the week of the
start. **The start itself is a run only when the rule produces it**: a start on a Monday is no run of
`BYDAY=FR`. Some calendars always count it as the first run, so with them a `COUNT` can end one run earlier
than it does here.

| Part | When the rule ends |
|---|---|
| `COUNT=10` | After ten runs, counting only those that the rule produces |
| `UNTIL=20261231T235959` | At that moment, itself included, on the clock of the zone |
| `UNTIL=20261231T225959Z` | The same, written in UTC, which is how the RFC asks for it |

---

## The next times

A service asks for the next time, waits for it, does its work, and asks again.

| Method | What it answers |
|---|---|
| `next_after(after)` | The first time after an instant; `None` when the rule has ended |
| `next_times(after, n)` | The next `n` times after an instant, to show them to a person |

A time is an instant, a `jiff::Timestamp`. It is always later than the one asked for, never the same, so
passing each answer back gives every time of the rule once and in order.

The search begins near the instant, not at the start of the rule, so one that began twenty years ago and
runs every minute answers as fast as one that began today, also when it has a `COUNT`.

---

## Dates left out

`without` leaves some dates out of a rule, which a calendar calls `EXDATE`.

```rust
let schedule = schedule.without(&["2026-12-25", "2027-01-04T02:30:00"])?;
```

- **A date** leaves out that whole day, on the clock of the zone
- **A date and time** leaves out only the run at that time
- **They still count for `COUNT`**: ten runs with one left out are nine
- **A date without a run** changes nothing, but leaving out every run is an error

---

## When the clocks change

One night a year skips an hour and another repeats one, in a time zone with summer time.

| Europe/Madrid | `FREQ=DAILY` at 02:30 | `FREQ=MINUTELY;INTERVAL=30` |
|---|---|---|
| 2027-03-28, when 02:00 becomes 03:00 | At 03:30, since 02:30 does not exist | At 01:30, then at 03:00, half an hour later |
| 2027-10-31, when 03:00 becomes 02:00 | At 02:30, only the first time | At 02:00 and 02:30 the first time, then at 03:00 |

A time that does not exist is moved by the hour that is missing, as the RFC says. A cron expression runs at
the end of the gap instead, at 03:00. Two runs that meet at the same moment become one.

A rule follows the clock on the wall, so **an hour that happens twice only counts the first time**, also for
a rule that repeats all day: it pauses for an hour. Where that matters, use the zone `UTC`, in which the
clocks never change.
