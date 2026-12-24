# time

Clocks and sleeping (Rust's `std::time` and `thread::sleep`), plus UTC calendar dates.

```
struct Date { year, month, day, hour, minute, second: i64 }

now_ms() -> i64          milliseconds since 1970-01-01T00:00:00Z
ticks_ns() -> i64        a clock that never goes back, for measuring
sleep_ms(ms: i64)        zero or less does not wait
date(ms: i64) -> Date    UTC
iso(ms: i64) -> str      "2026-12-24T21:05:00Z"
```

- To measure a duration subtract two `ticks_ns()`; `now_ms()` can jump when the system clock is changed.
- `date` and `iso` accept every `i64`, also negative ones (before 1970). They use the Gregorian calendar for all years and have no leap seconds. Milliseconds are dropped, rounding down.
- Year 0 is 1 BC. Outside 0..9999, `iso` writes the year with a sign: `-0001`, `+10000`.
- There are no time zones: for a fixed offset, add it to `ms` first (then the final `Z` is no longer true).

## Example

```koli
use time

fn main() {
    let ms = 1798146300000
    print(time.iso(ms))
    print(time.iso(-1))
    print(time.date(ms).year)
    let before = time.ticks_ns()
    time.sleep_ms(10)
    print(time.ticks_ns() > before)
}
```

```output
2026-12-24T21:05:00Z
1969-12-31T23:59:59Z
2026
true
```
