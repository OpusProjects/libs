# Cron

How a service uses the `cron-rs` crate: reading a cron expression from its configuration, finding when
it runs next, and what happens on the two days of the year when the clocks change.

- [Depending on the crate](#depending-on-the-crate)
- [Reading an expression](#reading-an-expression)
- [The fields](#the-fields)
- [The next times](#the-next-times)
- [Time zones](#time-zones)
- [When the clocks change](#when-the-clocks-change)

---

## Depending on the crate

A service names a release tag of this repository in its `Cargo.toml`, never a branch.

```toml
cron-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.9.0" }
```

The times are those of `jiff`, which a service that names them keeps as its own dependency, version 1.
It no longer needs `croner`. The feature `zones` is for schedules in a [time zone](#time-zones).

---

## Reading an expression

A `Cron` stands in the configuration where its text would, and is checked when the configuration loads.

```rust
use cron_rs::Cron;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Project {
    // schedule: "*/15 * * * *"
    schedule: Option<Cron>,
}
```

It is read from a string and written back as the same one. `Cron::parse` does it without serde. The error
is a text for the person who wrote the expression, and names the field that is wrong:

| Expression | Error |
|---|---|
| `61 * * * *` | `the minute '61' is wrong, it takes 0-59, or * for all` |
| `every day` | `it has 2 fields, and needs 5 (minute, hour, ...), or 6 with the seconds first` |
| `0 0 30 2 *` | `never has a time: no such day of the month exists in its months` |

Each one starts with the expression itself. A schedule that can never run is refused as well: without an
error, nobody would notice it until the day somebody misses what it should have done.

---

## The fields

An expression has 5 fields separated by spaces, or 6 with the seconds first.

| Field | Values |
|---|---|
| Second, only with 6 fields | `0-59`; with 5 fields it is 0 |
| Minute | `0-59` |
| Hour | `0-23` |
| Day of the month | `1-31`, or `L` for the last one |
| Month | `1-12` or `JAN-DEC` |
| Day of the week | `0-7` or `SUN-SAT`, where 0 and 7 are Sunday; `FRI#L` is the last Friday, `MON#1` the first Monday |

- **In every field**: `*` for all, lists (`1,15`), ranges (`9-17`) and steps (`*/15`)
- **Both kinds of day**: with a day of the month and a day of the week, either of the two is enough
- **Names**: `@hourly`, `@daily`, `@weekly`, `@monthly` and `@yearly`, but not `@reboot`, which is no time

A seventh field with the year is refused.

---

## The next times

A service asks for the next time, waits for it, does its work, and asks again.

```rust
while let Some(wait) = schedule.next_in() {
    tokio::time::sleep(wait).await;
    pull(&project).await;
}
```

| Method | What it answers |
|---|---|
| `next_in()` | How long from now until the next time, in UTC |
| `next_after(after, &zone)` | The first time after an instant |
| `next_times(after, &zone, n)` | The next `n` times after an instant, to show them to a person |

A time is an instant, a `jiff::Timestamp`. It is always later than the one asked for, never the same, so
passing each answer back gives every time once and in order. `None` means that there is no time left,
which only happens near the year 5000.

---

## Time zones

UTC needs nothing: `next_in` uses it, and the other two take `TimeZone::UTC`. Other zones need a feature.

```toml
cron-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.9.0", features = ["zones"] }
```

```rust
let zone = cron_rs::zone("Europe/Madrid")?;
let next = schedule.next_after(Timestamp::now(), &zone);
```

The feature compiles the whole time zone database into the service, which is why it is off by default. The
names are looked up there and never on the machine, since a container often has no database of its own.

`zone` fails for a name it does not know. Call it when the configuration loads, so that is found then.

---

## When the clocks change

In a time zone with summer time, one night a year skips an hour and another repeats one.

An expression **with an exact time** has no `*` and no `/` in its second, minute and hour, such as
`30 2 * * *` or `0 2,14 * * *`. It runs once on each of its days. **Any other** is an interval, such as
`*/30 * * * *`, and runs every time the clock shows one of its times.

| Europe/Madrid | `30 2 * * *` | `*/30 * * * *` |
|---|---|---|
| 2027-03-28, when 02:00 becomes 03:00 | At 03:00, since 02:30 does not exist | At 01:30, then at 03:00, half an hour later |
| 2027-10-31, when 03:00 becomes 02:00 | At 02:30, only the first time | In both hours: 02:00, 02:30, 02:00 and 02:30 |

Several exact times inside the hour that is skipped become one run at its end. An interval that is limited
to that hour, such as `*/20 2 * * *`, does not run on that day. None of this happens in UTC.
