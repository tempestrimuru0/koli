# glob

Unix shell style patterns (`*`, `?`, `[...]`, `**`), the counterpart of the Rust crate `glob` 0.3.4, its `Pattern` part. Write `use glob`, then call `glob.parse(p)`, `glob.matches(p, s)` and so on.

Only `/` is a path separator, as on Linux. The file system part of the crate (`glob`, `glob_with`, `Paths`, `GlobError`) is not here: a pattern is only compared with text.

## Types and functions

```
struct Options { case_sensitive: bool, literal_separator: bool, literal_leading_dot: bool }
struct Pattern { original: str, tokens: [Tok] }       the fields are internal: use the functions below

default_options() -> Options                          as MatchOptions::new(): case sensitive, no literal separator or dot
parse(pattern: str) -> Pattern!                       compiles; a syntax error fails with the crate's text
matches(p: Pattern, s: str) -> bool                   matches with default_options()
matches_with(p: Pattern, s: str, o: Options) -> bool
escape(s: str) -> str                                 puts ? * [ ] in brackets: the result matches only s
```

A syntax error fails with `Pattern syntax error near position P: MESSAGE`, where P counts characters, as in Rust:

```
wildcards are either regular `*` or recursive `**`
recursive wildcards must form a single path component
invalid range pattern
```

Options work as in the crate: `case_sensitive` false ignores the case of ASCII letters only; `literal_separator` true makes `*`, `?` and brackets fail on `/`; `literal_leading_dot` true makes wildcards fail on a leading `.` of a path component.

## Differences from the Rust crate

- **Separator.** Only `/` is a separator. On Windows the crate also takes `\` as a separator. Here `\` is an ordinary character, as on Linux.
- **No file system:** `glob`, `glob_with`, `Paths`, `GlobError`, `matches_path`, `matches_path_with`, `Pattern::as_str` and the `Display` / `FromStr` impls are not included. The crate's `Pattern` fields are not public.
- **No `PatternError` type.** The error is a text, through `!`, with the same wording and position as the crate's `Display`.
- **Positions** count characters (code points), as in the crate. A byte that is not valid UTF-8 counts as one character of its own.
- **`escape`** works on bytes. The result is the same for valid UTF-8, because `? * [ ]` are ASCII and never part of a longer character.
- **Time.** As in the crate, the matcher is a backtracking search: a pattern with many `*` against a long text can take long. Its recursion depth is the number of `*` tokens, so very long patterns with many `*` have a limit set by the stack. Measured with a pattern of `*a` repeated n times against n characters: n = 200 000 works (`koli run` and `koli build --fast`, about 0.3 s); n = 500 000 ends with a stack overflow (`koli run` and the built program both abort). Keep patterns well below 200 000 stars.
- **Options** are the three fields above; the crate's `MatchOptions` with its `Default` (case sensitive false) is not reproduced: `default_options()` is `MatchOptions::new()`.

## How it was checked

- The tests are the cases of the crate's tests for `Pattern` (syntax errors with their positions, wildcards, `**`, ranges, escape, case insensitivity, literal separator, literal leading dot), with 100 KB texts. Their expected output comes from the original crate, not from koli. Exceptions: invalid UTF-8, which the crate does not accept, and the 100 KB cases; their expected values are written from the definition.
- 2200 random patterns, each compared on a text that often matches it, and 2200 random escapes, against the original crate. Zero differences. Of the matching results, 197 were `true`, 1491 `false` and 512 syntax errors, with their messages.
- Random bytes, many of them invalid UTF-8, were run through `parse`, `matches_with` and `escape`: no trap.

## Example

```koli
use glob

fn main() {
    let p = glob.parse("src/**/*.[ch]") else err {
        print(err)
        return
    }
    print(glob.matches(p, "src/util/io.c"))
    print(glob.matches(p, "src/util/io.rs"))
    let ci = glob.Options(case_sensitive: false, literal_separator: false, literal_leading_dot: false)
    print(glob.matches_with(p, "SRC/x.H", ci))
    print(glob.escape("file[1].txt"))
    let bad = glob.parse("a/**b") else err {
        print(err)
        return
    }
    print(glob.matches(bad, "a/b"))
}
```

```output
true
false
true
file[[]1[]].txt
Pattern syntax error near position 4: recursive wildcards must form a single path component
```
