# semver

Parsing, ordering and matching of Cargo's flavor of Semantic Versioning, the counterpart of Rust's `semver` crate 1.0.28. Strings are bytes: the parser reads ASCII only, and any other byte ends an identifier. Numbers are `i64`.

Write `use semver`. The functions are called as `semver.name(...)`.

## Types and functions

```
struct Version { major: i64, minor: i64, patch: i64, pre: str, build: str }   // pre and build: their text, "" when absent
struct Req { comparators: [Comparator] }                                        // no comparators means `*`
struct Comparator { op: Op, major: i64, has_minor: bool, minor: i64, has_patch: bool, patch: i64, pre: str }
enum Op { exact, greater, greater_eq, less, less_eq, tilde, caret, wildcard }

parse(s: str) -> Version!                  "1.2.3-alpha.1+build.5"; the message is the crate's error
to_text(v: Version) -> str                 "1.2.3", with "-pre" and "+build" when present
compare(a: Version, b: Version) -> i64     -1, 0 or 1; the total order, build metadata included
compare_precedence(a, b) -> i64            -1, 0 or 1; build metadata ignored
parse_req(s: str) -> Req!                  ">=1.2.3, <1.8.0", "^1", "1.*", "*"
req_to_text(r: Req) -> str                 the requirement as the crate prints it, e.g. "^1.0.0, ^0.4.0"
matches(r: Req, v: Version) -> bool        whether v satisfies every comparator
```

- `Comparator` and `Op` are the parts of a `Req`; `parse_req` and `matches` are what you need.
- The order of versions is the crate's: numbers by value, a pre-release before its release, pre-release
  identifiers numbers before text, build metadata compared with leading zeros counted.
- `matches` follows the crate's rule for pre-releases: a version with a pre-release matches only when a
  comparator has the same major.minor.patch and a pre-release.
- The grammar is the crate's: spaces are allowed around operators and commas, `x`, `X` and `*` are wildcards,
  a requirement holds at most 32 comparators, and `*`, `x` or `X` alone is the whole requirement (with other comparators it is an error).

## Differences from the crate

- **Numbers.** The parts of a version and the numbers of a requirement are `i64`. A number above
  9223372036854775807 gives the crate's error for a number above u64, `value of ... exceeds u64::MAX`, which
  the crate does not give for numbers up to 18446744073709551615. Above that the errors are the same.
- **Text.** Strings are bytes. The crate takes valid UTF-8 only; for other bytes the library does not fail, and
  a bad byte in an error message is printed as U+FFFD. Such inputs are not compared with the crate.
- **Messages with characters.** The messages quote the bad character as Rust's `{:?}` does. The library
  carries the table of code points that Rust writes as `\u{..}` (914 ranges, from 0x80 up to 0x10FFFF). It was
  taken from the crate itself, so it follows the Unicode version of the Rust build that produced it.
- Not present: the `Comparator` API (`Comparator::parse`, `matches`, and the error of a comparator alone, which
  is reported as part of a requirement), `Prerelease` and `BuildMetadata` (their text is `pre` and `build`),
  `Version::new`, `VersionReq::STAR` and `default`, `Display` padding such as `{:20}`, `Hash`, `Debug`, serde,
  and the `FromIterator` impl.
- `compare` and `compare_precedence` return `-1`, `0` or `1` as numbers, where Rust returns an `Ordering`.

## Example

```koli
use semver

fn main() {
    let v = semver.parse("1.2.3-alpha.1+build.5") else err {
        print("error: ", err)
        return
    }
    print(semver.to_text(v), " major=", v.major, " pre=", v.pre, " build=", v.build)
    let r = semver.parse_req(">=1.2.3, <1.8.0") else err {
        print("error: ", err)
        return
    }
    print(semver.req_to_text(r))
    for s in ["1.3.0", "1.2.3-alpha.1", "1.8.0", "2.0.0"] {
        let w = semver.parse(s) else err {
            print("error: ", err)
            continue
        }
        print(s, " matches: ", semver.matches(r, w))
    }
    let a = semver.parse("1.0.0-alpha") else err {
        return
    }
    let b = semver.parse("1.0.0") else err {
        return
    }
    print("alpha vs release: ", semver.compare(a, b))
    let bad = semver.parse_req("1.2 || 1.3") else err {
        print("error: ", err)
        return
    }
    print(semver.req_to_text(bad))
}
```

```output
1.2.3-alpha.1+build.5 major=1 pre=alpha.1 build=build.5
>=1.2.3, <1.8.0
1.3.0 matches: true
1.2.3-alpha.1 matches: false
1.8.0 matches: false
2.0.0 matches: false
alpha vs release: -1
error: expected comma after minor version number, found '|'
```
