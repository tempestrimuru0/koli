# strsim

String similarity and edit distances, the counterpart of the Rust crate `strsim` 0.11.1. Write `use strsim`, then call `strsim.levenshtein(a, b)` and so on.

Strings are compared **by characters** (Unicode code points), as in Rust. A byte that is not part of valid UTF-8 counts as one character of its own (`1114112 + byte`), so no input stops the program.

## Types and functions

```
hamming(a: str, b: str) -> i64!                       positions where characters differ; fails if the lengths differ
levenshtein(a: str, b: str) -> i64                    insertions, deletions and substitutions
osa_distance(a: str, b: str) -> i64                   like Levenshtein, with adjacent transpositions (each substring edited once)
damerau_levenshtein(a: str, b: str) -> i64            like OSA, substrings may be edited any number of times
normalized_levenshtein(a: str, b: str) -> f64         1.0 - levenshtein / longest length; 1.0 for two empty strings
normalized_damerau_levenshtein(a: str, b: str) -> f64 the same with the Damerau distance
jaro(a: str, b: str) -> f64                           Jaro similarity, 0.0 to 1.0
jaro_winkler(a: str, b: str) -> f64                   Jaro with a boost for a common prefix of up to 4 characters
sorensen_dice(a: str, b: str) -> f64                  Sorensen-Dice on bigrams; white space is ignored
```

The error of `hamming` is `Differing length arguments provided`, the same text as in Rust. Use it with `else err`, or with `try` inside a function that returns `!`.

All the `f64` results are computed with the same operations in the same order as the crate, so they are identical bit for bit to the original (checked, see below).

## Differences from the Rust crate

- **Generic functions are not included.** `generic_hamming`, `generic_jaro`, `generic_jaro_winkler`, `generic_levenshtein` and `generic_damerau_levenshtein` work on any sequence in Rust; koli has no generics, so there are only the `str` functions.
- **No `StrSimError` type.** The error is the text of the message, through `!`.
- **Integers are `i64`** (Rust uses `usize`). A distance cannot exceed the length of the strings, so this does not limit any valid input.
- **Invalid UTF-8.** Rust cannot hold invalid UTF-8 in a `str`. Here each byte that is not part of a valid character is one character of its own, equal only to itself. For `sorensen_dice`, such a byte counts 1 in the byte lengths used by the formula.
- **Byte lengths in `sorensen_dice`.** As in the crate, the "string too short" test and the denominator use the UTF-8 byte length of the strings without white space, not the number of characters.
- **White space** is the Unicode `White_Space` property, the same set as Rust's `char::is_whitespace`.
- **Time and memory:** as in the crate, the edit distances take time proportional to the product of the lengths and memory proportional to the lengths (not to their product). `hamming` and `sorensen_dice` are linear and were tested with 100 KB strings. The other functions were not run on 100 KB inputs (a 100 KB by 100 KB edit distance is quadratic, in the crate too).

## How it was checked

- The tests are the vectors of the crate's test suite, with the same strings, plus edge cases. Their expected output comes from the original crate, not from koli. Exceptions: invalid UTF-8, which the crate does not accept, and the 100 KB cases; their expected values are written from the definition.
- 2200 random cases per function were compared with the original crate: strings from a mixed alphabet (ASCII, white space of several kinds, accented and CJK letters, a 4-byte emoji), about 60% of them small edits of the other string. Zero differences.
- Random bytes, many of them invalid UTF-8, were run through every function: no trap.

## Example

```koli
use strsim

fn main() {
    print(strsim.levenshtein("kitten", "sitting"))
    print(strsim.osa_distance("ca", "abc"))
    print(strsim.damerau_levenshtein("ca", "abc"))
    print(strsim.normalized_levenshtein("kitten", "sitting"))
    print(strsim.jaro_winkler("martha", "marhta"))
    print(strsim.sorensen_dice("french", "quebec"))
    print(strsim.sorensen_dice("feris", "ferris"))
    let d = strsim.hamming("hamming", "ham") else err {
        print("error: ", err)
        return
    }
    print(d)
}
```

```output
3
3
2
0.5714285714285714
0.9611111111111111
0.0
0.8888888888888888
error: Differing length arguments provided
```
