# text

String functions, the counterpart of the methods of Rust's `str` and `String`. A `str` is bytes:
widths and positions count bytes, and changes of case touch only ASCII letters.

```koli
struct Split { left: str, right: str }

fn replace(s: str, from: str, to: str) -> str
fn upper(s: str) -> str
fn lower(s: str) -> str
fn repeat(s: str, n: i64) -> str
fn pad_left(s: str, width: i64, fill: str) -> str
fn pad_right(s: str, width: i64, fill: str) -> str
fn lines(s: str) -> [str]
fn contains(s: str, part: str) -> bool
fn count(s: str, part: str) -> i64
fn last_index_of(s: str, part: str) -> i64?
fn reverse(s: str) -> str
fn strip_prefix(s: str, p: str) -> str?
fn strip_suffix(s: str, p: str) -> str?
fn split_once(s: str, sep: str) -> Split?
```

- `replace` with an empty `from` inserts `to` before each UTF-8 character and at the end.
- `repeat` with `n` of zero or less gives `""`.
- `pad_left` and `pad_right` repeat `fill` and cut it to reach exactly `width` bytes; an empty `fill` or a
  text already that long is returned as it is.
- `lines` works like `str::lines`: it removes `\n` and `\r\n`, adds no empty last line, and keeps a `\r`
  that is not followed by `\n`.
- `count` counts occurrences that do not overlap; with an empty `part` it gives the number of UTF-8 characters plus one.
- `reverse` reverses bytes, so it breaks characters that are longer than one byte.

## Example

```koli
use text

fn main() {
    for line in text.lines("name = koli\r\nkind=language\n") {
        let pair = text.split_once(line, "=") else continue
        let key = text.pad_right(trim(pair.left), 6, ".")
        print(key, " ", text.upper(trim(pair.right)))
    }
    print(text.replace("a-b-c", "-", ", "))
    print(text.count("banana", "a"), " ", text.last_index_of("banana", "na") else -1)
}
```

Output:

```
name.. KOLI
kind.. LANGUAGE
a, b, c
3 4
```
