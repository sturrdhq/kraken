# std/clock

The time of day, measuring how long something takes, and waiting.

## The time

```kraken
import "std/clock"

fn main() {
    print(clock.now_ms() > 0)
    print(clock.iso_text(0))
    print(clock.http_date(0))
    print(clock.parse_iso("1970-01-01T00:00:01.000Z"))
}
//> true
//> 1970-01-01T00:00:00.000Z
//> Thu, 01 Jan 1970 00:00:00 GMT
//> 1000
```

A time is a number of milliseconds since the start of 1970, in UTC.

## Measure

Use [`monotonic_ns`](#monotonic_ns) and not `now_ms`, because the clock of a computer can be set to another time in between.

```kraken
import "std/clock"

fn main() {
    let start = clock.monotonic_ns()
    clock.sleep_ms(2)
    let ms = (clock.monotonic_ns() - start) / 1000000
    print(ms >= 2)
}
//> true
```

`monotonic_ns` stands still while the computer sleeps. For the age of something that is kept for hours, such as a value in a cache, use `now_ms`.

In a [task](concurrency.md), wait with [`sync.sleep_ms`](std-sync.md#sleep_ms) instead, so that other tasks can go on.

## Reference

Everything in `std/clock`:

| Name | What it is |
| :--- | :--- |
| [`now_ms`](#now_ms) | Returns the current wall-clock time as milliseconds since the Unix epoch (1970-01-01T00:00:00Z). |
| [`monotonic_ns`](#monotonic_ns) | Returns a monotonic timestamp in nanoseconds for measuring elapsed time. |
| [`sleep_ms`](#sleep_ms) | Pauses the current thread for at least `ms` milliseconds. |
| [`iso_text`](#iso_text) | Formats `unix_ms` as an RFC 3339 UTC timestamp (`YYYY-MM-DDTHH:MM:SS.sssZ`). |
| [`http_date`](#http_date) | Formats `unix_ms` as an HTTP GMT date header (`Thu, 01 Jan 1970 00:00:00 GMT`). |
| [`parse_iso`](#parse_iso) | Reads a date like the ones from `iso_text` and returns its milliseconds since 1970, or `none` if there is no such date, such as 30 February. |
| [`parse_http_date`](#parse_http_date) | Reads the date of an HTTP header such as `If-Modified-Since` and returns its milliseconds since 1970, or `none` if there is no such date. |

## Functions

### now_ms

```api
fn now_ms() -> int
```

Returns the current wall-clock time as milliseconds since the Unix epoch (1970-01-01T00:00:00Z).

### monotonic_ns

```api
fn monotonic_ns() -> int
```

Returns a monotonic timestamp in nanoseconds for measuring elapsed time.

### sleep_ms

```api
fn sleep_ms(ms: int)
```

Pauses the current thread for at least `ms` milliseconds.

### iso_text

```api
fn iso_text(unix_ms: int) -> str
```

Formats `unix_ms` as an RFC 3339 UTC timestamp (`YYYY-MM-DDTHH:MM:SS.sssZ`).

### http_date

```api
fn http_date(unix_ms: int) -> str
```

Formats `unix_ms` as an HTTP GMT date header (`Thu, 01 Jan 1970 00:00:00 GMT`).

### parse_iso

```api
fn parse_iso(text: &str) -> int?
```

Reads a date like the ones from `iso_text` and returns its milliseconds since 1970, or `none` if there
is no such date, such as 30 February.

It reads every date of RFC 3339, also with an offset such as `2026-12-24T21:03:00+01:00`. A day alone,
such as `2026-12-24`, is its first moment in UTC. A time without `Z` or an offset gives `none`, because
nobody knows which part of the world it is for.

Years go from 0 to 9999. After the point, only the first three digits count. The second 60 is allowed,
and it is the first one of the next minute.

### parse_http_date

```api
fn parse_http_date(text: &str) -> int?
```

Reads the date of an HTTP header such as `If-Modified-Since` and returns its milliseconds since 1970,
or `none` if there is no such date.

It also reads the two older forms that HTTP still allows: `Sunday, 06-Nov-94 08:49:37 GMT` and
`Sun Nov  6 08:49:37 1994`. A year with two digits is never more than 50 years ahead of this one.

It doesn't check whether the date is on that day of the week. For a date before 1970, the number is
negative. The second 60 is allowed, and it is the first one of the next minute.
