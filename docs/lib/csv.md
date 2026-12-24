# csv

Read and write CSV text (RFC 4180), like the Rust crate `csv`.

```
parse(s: str) -> [[str]]!
parse_with(s: str, sep: i64) -> [[str]]!
column(rows: [[str]], name: str) -> i64?
write(rows: [[str]]) -> str
write_with(rows: [[str]], sep: i64) -> str
```

- Fields may be quoted; inside quotes `""` is one quote, and separators and line breaks are data.
- Rows end with `\n` or `\r\n`. Completely empty lines are skipped. A final line break adds no row.
- Errors carry the line number: a quoted field that is not closed (the line where it opens), or text after a closing quote.
- A quote in the middle of an unquoted field is kept as it is.
- `column` is the position of `name` in the first row, or `none`.
- `write` quotes only where needed and ends every row with `\n`. A row holding one empty field is written as `""`.
  A row with no fields becomes an empty line, so reading it back skips it.
- The separator is any byte except `"`, `\n` and `\r`. `parse_with` returns an error for those; `write_with` stops the program.

## Example

```koli
use csv

fn main() {
    let rows = csv.parse("name,note\nann,\"likes a, b\"\nbob,\"says \"\"hi\"\"\"\n") else err {
        print(err)
        return
    }
    let note = csv.column(rows, "note") else -1
    for i in 1..len(rows) { print(rows[i][0], ": ", rows[i][note]) }
    print(csv.write_with(rows, ';'))
}
```

```output
ann: likes a, b
bob: says "hi"
name;note
ann;likes a, b
bob;"says ""hi"""

```
