# io

One line at a time from standard input, and messages to standard error (Rust's `stdin().read_line` and `eprintln!`).

```
read_line() -> str?      the next line without its line ending; none at the end
eprint(text: str)        writes the text and a new line to standard error
```

To read all of standard input at once use the builtin `read_input()`. Output already printed is flushed before `read_line` waits, so prompts appear in time. Printed lines that go to a file or a pipe are written in blocks, at the latest a hundredth of a second after `print`; on a terminal each line appears at once.

## Example

```koli
use io

fn main() {
    var total = 0
    while let line = io.read_line() {
        let n = parse_i64(line) else {
            io.eprint("not a number: " + line)
            continue
        }
        total += n
    }
    print("total: ", total)
}
```

With the input lines `3`, `x` and `4`, standard error receives `not a number: x` and standard output is:

```output
total: 7
```
