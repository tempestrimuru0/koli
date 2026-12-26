# Writing koli: a guide for AI models

This page is all you need to write correct koli. Every example here is compiled and run by the test `tests/guide.rs`. Give this file to a model as context before asking it for koli code.

## The rules that matter most

1. One statement per line, no `;`. A block with a single statement may stay on one line: `if x < 0 { return 0 }`.
2. A program starts at `fn main() { }`. Libraries come with `use NAME`. There are no methods, macros, generics, closures or exceptions.
3. No shadowing: a name that is visible cannot be declared again.
4. No implicit conversions: use `to_f64(i)`, `to_i64(x)`, `to_str(x)`.
5. Overflow, bad indexes and division by zero stop the program with the position of the error. They never give a wrong result silently.
6. A value that may be missing is `T?`, a result that may fail is `T!`. You must unwrap them.
7. An array has one owner. Reading a part of it does not copy; keeping a part needs `copy(...)`.

## Commands

```
koli check FILE              check only (add --json for machine-readable errors)
koli run FILE                compile in memory and run, starts in milliseconds
koli run --llvm FILE         same, with the optimizing engine
koli run FILE -- ARG...      arguments for the program
koli build FILE -o OUT.exe   standalone optimized program (Linux: -o OUT, no .exe)
```

Error codes such as `E0401` are stable. The `help` line often contains the exact code to paste.

## Basics

```koli
struct Item {
    name: str,
    qty: i64,
}

fn total(items: [Item]) -> i64 {
    var sum = 0
    for it in items {
        sum += it.qty
    }
    return sum
}

fn fill(a: mut [i64], v: i64) {
    for i in 0..len(a) {
        a[i] = v
    }
}

fn main() {
    var items = [Item(name: "pen", qty: 3)]
    push(mut items, Item(name: "ink", qty: 2))
    items[0].qty += 1
    print("total: ", total(items))
    var a: [i64] = array(5, 0)
    fill(mut a, 7)
    for i, x in a {
        if i > 2 and x % 7 == 0 { print(i) }
    }
    var n = 10
    while n > 0 and not (n % 7 == 0) {
        n -= 1
    }
    if n == 7 {
        print(to_f64(n) / 2.0)
    } else {
        print("no")
    }
}
```

```output
total: 6
3
4
3.5
```

- **Types:** `i64`, `f64`, `bool`, `str`, structs, enums, arrays `[T]` of any type, `T?`, `T!`. Numbers: `1_000_000`, `2.5`, `1e9` (an `f64`).
- **Variables:** `let` is immutable, `var` is mutable. The type can be written (`var done: [bool] = array(n, false)`) and is required where it cannot be inferred: `var a: [Item] = []`, `var x: i64? = none`. `+= -= *= /= %=` work on variables, fields and elements.
- **Operators:** `+ - * / %`, unary minus, `== != < <= > >=`, `and or not`. `and` and `or` stop as soon as the result is known; mixing them needs parentheses. `%` is only for `i64`. There are no bit operators: use `bit_and`, `bit_or`, `bit_xor`, `bit_not`, `shl(x, n)` and `shr(x, n)` (logical; `n` in 0..63). `wrapping_add` and `wrapping_mul` wrap on overflow.
- **Loops:** `for i in a..b` excludes `b`. `for x in a` walks an array or the bytes of a `str`; `for i, x in a` also gives the position; `_` ignores either. The body cannot modify the array being walked. `while`, `break`, `continue` as usual. A function with a return type always ends with `return`.
- **Arrays:** `[1, 2, 3]`, `[]`, `array(n, value)`, nested at will. Read and write at any depth: `g[i][j] += 1`, `nodes[i].edges[k]`. Functions: `len(a)`, `copy(a)`, `sort(mut a)`, `swap(mut a, i, j)`, `push(mut a, v)`, `pop(mut a)` (removes and returns the last), `index_of(a, v)` (an `i64?`).
- **Structs:** `Item(name: "x", qty: 1)`, all fields, in order. Whole structs cannot be printed or compared.
- **Text:** a `str` is bytes. `s[i]` is an `i64`, like `'a'`. `len(s)`, `slice(s, from, to)` with `to` excluded, `+` joins two `str`, `==` and `<` compare bytes. `split(s, sep)`, `fields(s)` (words separated by spaces, tabs or new lines), `join(a, sep)`, `trim(s)`, `starts_with(s, p)`, `ends_with(s, p)`, `index_of(s, part)`, `chr(byte)`, `to_str(x)`, `parse_i64(s)` (`i64?`), `parse_f64(s)` (`f64?`). `all_in(x, "A-Za-z0-9_")` is true if every byte of `x` is in the set. Escapes: `\n \r \t \" \\`.
- **Input and output:** `read_input()` returns all of standard input. `print(a, b, c)` writes the values with nothing between them, then a new line.
- **Math:** `sqrt`, `abs`, `min`, `max`.

## Memory: who owns what

```koli
struct Team {
    name: str,
    members: [str],
}

fn make(name: str, members: own [str]) -> Team {
    return Team(name: name, members: members)
}

fn rename(t: mut Team, name: str) {
    t.name = name
}

fn main() {
    var people = ["ann", "bob"]
    push(mut people, "eve")
    var t = make("red", people)
    rename(mut t, "blue")
    let first = t.members[0]
    var other = copy(t.members)
    push(mut other, "dan")
    print(t.name, " ", first, " ", len(t.members), " ", len(other))
}
```

```output
blue ann 3 4
```

- A whole name is **given away**: after `let b = a`, `push(mut c, a)` or `return a`, do not use `a` until you assign it again.
- A part is **looked at**, not copied: `let row = g[i]`, `for n in nodes`. It is read-only, and while you use it you cannot modify `g`.
- To keep a part, copy it: `copy(g[i])`.
- Parameters are read-only and never copied. To modify one, write `mut` in the signature **and** in the call. To keep one, write `own` in the signature; the caller gives the name away, or passes `copy(x)`.
- The same array cannot appear twice in a call that modifies it.

## Enums and `match`

```koli
enum Shape {
    circle(r: f64),
    rect(w: f64, h: f64),
    empty,
}

fn area(s: Shape) -> f64 {
    return match s {
        circle(r) => 3.0 * r * r
        rect(w, h) => w * h
        empty => 0.0
    }
}

fn main() {
    let shapes = [Shape.circle(1.0), Shape.rect(2.0, 3.0), Shape.empty]
    for s in shapes {
        print(area(s))
    }
    match "+" {
        "+", "-" => print("sum")
        else => print("other")
    }
}
```

```output
3.0
6.0
0.0
sum
```

Every branch is `case(a, b) =>` followed by a value, a statement or a block. All cases are needed, or `else =>`. `_` ignores a field. `match` also works on `i64`, `str` and `bool` with literals; there `else` is required. As a value it goes after `let`, `var`, `=` or `return`. A type cannot contain itself yet: use an array and indexes for trees.

## Missing values and errors

```koli
struct Pair {
    key: str,
    value: i64,
}

fn parse(line: str) -> Pair! {
    let eq = index_of(line, "=") else fail "no = in " + line
    let v = parse_i64(slice(line, eq + 1, len(line))) else fail "not a number: " + line
    return Pair(key: slice(line, 0, eq), value: v)
}

fn load(text: str) -> [Pair]! {
    var out: [Pair] = []
    for line in split(text, "\n") {
        if len(line) == 0 { continue }
        push(mut out, try parse(line))
    }
    return out
}

fn first(pairs: [Pair], key: str) -> i64? {
    for p in pairs {
        if p.key == key { return p.value }
    }
    return none
}

fn main() {
    let pairs = load("a=1\nb=2") else err {
        print(err)
        return
    }
    print(first(pairs, "b") else -1)
    if let v = first(pairs, "z") {
        print(v)
    } else {
        print("no z")
    }
    load("x") else err {
        print(err)
    }
}
```

```output
2
no z
no = in x
```

| Form | When the value is missing |
|---|---|
| `try e` | the function returns the same `none` or error |
| `e else v` | the value is `v` |
| `let x = e else return ...` (or `continue`, `break`, `fail "..."`, `panic("...")`) | leaves |
| `let x = e else { ... }`, `else err { ... }` | runs the block, which must leave |
| `if let x = e { } else { }` | runs the other branch |
| `while let x = e { }` | the loop ends |
| `f() else err { }` | handles the error of a call used as a statement |

A `T?` function returns the value or `none`; a `T!` function returns the value or `fail "message"`; `-> !` returns nothing but may fail. `x == none` is a `bool`. Inside an expression `else` needs parentheses: `(e else 0) + 1`. In `main`, `try` and `fail` write the error and exit with code 1.

## Parallel loops

```koli
fn main() {
    let n = 8
    var out = array(n * 2, 0)
    par for i in 0..n, row in mut out by 2 {
        row[0] = i
        row[1] = i * i
    }
    print(out[14], " ", out[15])
}
```

```output
7 49
```

`par for` splits the array into parts of the given size, one per iteration. `len(out)` must be `n * 2`. The result is always the same as with a normal loop.

## Libraries

`use NAME` goes before every other declaration and gives a library included in koli; call it as `NAME.function(...)`. The program needs no download and no extra file.

```koli
use json
use map
use text

fn main() {
    var count = map.text()
    for w in fields("the cat and the dog and the bird") {
        map.add(mut count, w, 1)
    }
    for w in map.keys(count) {
        print(text.pad_right(w, 5, "."), map.get(count, w) else 0)
    }
    let d = json.parse("{\"name\": \"pen\", \"tags\": [1, 2]}") else err {
        print(err)
        return
    }
    let root = json.root(d)
    let name = json.get(d, root, "name") else return
    print(json.as_str(d, name) else "no name")
}
```

```output
the..3
cat..1
and..2
dog..1
bird.1
pen
```

| Library | Main functions |
|---|---|
| `text` | `replace(s, from, to)` `upper` `lower` `repeat(s, n)` `pad_left(s, width, fill)` `pad_right` `lines(s)` `contains(s, part)` `count(s, part)` `last_index_of` `reverse` `strip_prefix` `strip_suffix` (a `str?`) `split_once(s, sep)` (a `text.Split?` with `left`, `right`) |
| `map` | keys `str`, values `i64`: `text()` makes an empty `map.Text`, `set(mut m, k, v)` `get(m, k)` (an `i64?`) `has` `add(mut m, k, amount)` `remove(mut m, k)` (a `bool`) `size` `keys(m)` in insertion order. Keys `i64`: `int()`, `set_int`, `get_int` and so on. For other values store an index into an array |
| `heap` | priority queue, smallest key first: `new()` `add(mut h, key, value)` `take(mut h)` and `peek(h)` (a `heap.Entry?` with `key`, `value`) `size` |
| `json` | `parse(s)` (a `json.Doc!`), then nodes are `i64`: `root(d)` `kind(d, n)` `get(d, n, name)` `at(d, n, i)` `size` `key(d, n, i)` `as_i64` `as_f64` `as_str` `as_bool` `write(d, n)`. To build: `new()`, `add_i64(mut d, v)`, `add_str`, `add_array(mut d, nodes)`, `add_object(mut d, keys, nodes)` |
| `csv` | `parse(s)` (a `[[str]]!`) `write(rows)` `column(rows, name)` `parse_with(s, sep)` |
| `base64`, `hex` | `encode(s)` `decode(s)` (a `str!`); `base64.encode_url`, `base64.decode_url` |
| `hash` | `sha256(s)` and `hmac_sha256(key, s)` in hex, `sha256_bytes` `crc32` `fnv1a` |
| `rand` | `new(seed)` makes a `rand.Rng`: `next(mut r)` `below(mut r, n)` `between(mut r, from, to)` `unit(mut r)` in [0, 1) `chance(mut r, p)` `shuffle(mut r, mut a)`. Not for passwords or keys |
| `math` | `sin` `cos` `tan` `atan2` `exp` `ln` `log10` `pow` `floor` `ceil` `round` `trunc` `pi()` on `f64`; `gcd` `lcm` `powi` `pow_mod` `isqrt` `clamp` `sign` `is_prime` on `i64` |
| `fs` | `read_file(path)` (a `str!`) `write_file(path, data)` `append_file` `remove_file` `make_dir` `list_dir` (a `[str]!`) `exists` `join_path` `file_name` `extension` |
| `env` | `args()` (a `[str]`; `koli run FILE -- a b`) `env_var(name)` (a `str?`) `exit(code)` |
| `time` | `now_ms()` `ticks_ns()` `sleep_ms(ms)` `iso(ms)` `date(ms)` |
| `io` | `read_line()` (a `str?`, `none` at the end) `eprint(s)` |
| `bigint` | integers of any size: `parse(s)` (a `bigint.Big!`) `from_i64(n)` `to_text(a)` `add` `subtract` `multiply` `divide` `remainder` `power(a, n)` `mod_pow(a, e, m)` `gcd` `isqrt` `compare(a, b)` (-1, 0 or 1) `as_i64(a)` (an `i64?`) |
| `strsim` | how alike two texts are: `levenshtein(a, b)` `damerau_levenshtein` `osa_distance` in `i64`; `normalized_levenshtein` `jaro` `jaro_winkler` `sorensen_dice` in `f64`, 1.0 when equal |
| `glob` | `parse("src/**/*.c")` (a `glob.Pattern!`) `matches(p, s)` `escape(s)`: patterns on texts, it does not read folders |
| `semver` | `parse("1.2.3")` (a `semver.Version!`) `parse_req(">=1.2, <2")` (a `semver.Req!`) `matches(req, version)` `compare(a, b)` `to_text(v)` |
| `percent` | URLs and forms: `encode_component(s)` `decode(s)` `parse_form(s)` (a `[percent.Field]` with `name`, `value`) `write_form(pairs)` |

Each one has a page in [docs/lib](https://github.com/tempestrimuru0/koli/tree/main/docs/lib).

## Using your own files

`use "shapes.koli"` uses a file next to the one that says it. Names are written `module.name`: `shapes.area(c)`, `shapes.Circle(r: 1.0)`. There is no `as`, and there are no private names. `koli check --lib FILE` checks a file that has no `main`.

## Calling Rust crates

Any Rust crate can be used through a small Rust library that says which functions to show. It needs Rust installed to build, not to run. Next to `main.koli` make a folder, here `words`:

```toml
# words/Cargo.toml
[package]
name = "words"
version = "0.1.0"
edition = "2021"

[lib]
crate-type = ["cdylib"]

[dependencies]
regex = "1"
koli-ffi = { git = "https://github.com/tempestrimuru0/koli-ffi" }
```

```rust
// words/src/lib.rs
use regex::Regex;

koli_ffi::export! {
    fn find_all(pattern: &str, text: &str) -> Result<Vec<String>, regex::Error> {
        let found = Regex::new(pattern)?;
        Ok(found.find_iter(text).map(|m| m.as_str().to_string()).collect())
    }
}
```

and declare the same functions in koli, in a block with the name of the folder:

```koli
extern "words" {
    fn find_all(pattern: str, text: str) -> [str]!
}

fn main() {
    for w in try find_all("[0-9]+", "a1 b22") {
        print(w)
    }
}
```

`koli run main.koli` builds the crate and runs the program. `koli build` puts `words.dll` (Linux: `libwords.so`) next to the program: give both files.

| koli | Rust parameter | Rust return |
|---|---|---|
| `i64`, `f64`, `bool` | the same | the same |
| `str` | `&str`, `&[u8]` | `String`, `Vec<u8>` |
| `[i64]`, `[f64]`, `[str]` | `&[i64]`, `&[f64]`, `Vec<&str>` | `Vec<i64>`, `Vec<f64>`, `Vec<String>` |
| `T?` | | `Option<T>` |
| `T!`, `-> !` | | `Result<T, E>`, `Result<(), E>` |

Other types do not cross: send a struct as its fields or as JSON. Parameters have no `mut` and no `own`. A call costs some tens of nanoseconds, so give Rust whole jobs, not single steps of a loop. `extern` calls are not allowed in a `par for`.

## Counting and sorting

To count things use `map`, as above; for small whole numbers use an array as a table: `count[x] += 1`. For results in order sort the keys: `var k = map.keys(m)`, then `sort(mut k)`. To sort by something else, sort an array of `str` or `i64` keys built for the purpose, or use `heap`.

## Mistakes models make

| Wrong | Right |
|---|---|
| `a.len()`, `s.trim()` | `len(a)`, `trim(s)` |
| `let x = 1;` | `let x = 1` |
| `x as f64` | `to_f64(x)` |
| `fill(a, 7)` when `fill` modifies `a` | `fill(mut a, 7)` |
| `if a and b or c` | `if (a and b) or c` |
| `print("{x}")` | `print(x)` |
| `let row = g[i]` then `push(mut out, row)` | `push(mut out, copy(g[i]))` |
| `parse_i64(s) + 1` | `(parse_i64(s) else 0) + 1` |
| declaring `i` again in an inner loop | a different name |
| `import json`, `use "json"` | `use json` |
| `m.get(k)` on a map | `map.get(m, k)` |
| your own `fn trim`, `fn fields`, `fn to_i64` | another name: the built-in functions cannot be redefined |
| `let LIMIT = 10` outside a function | `fn limit() -> i64 { return 10 }`: only functions, types and `use` stay outside |
| `parse_i64("+5")` | remove the `+` first: only `-` and digits are accepted |

## When a program stops

| Exit code | Meaning |
|---|---|
| 0 | it finished |
| 1 | `koli` found errors in the source and ran nothing |
| 2 | wrong options, or a file that cannot be read (with `--json` also a line with code `E0902`) |
| 101 | the program stopped itself: `trap[T03] main.koli:4:13: index out of bounds` |

The traps are `T01` overflow, `T02` division by zero, `T03` index, `slice`, `pop`, `chr` or `split` out of range, `T04` length or memory, `T05` conversion, `T07` shift, `T08` `panic`, `T09` `extern`. A recursion that never ends has no position: the program ends with `has overflowed its stack`. Expressions and blocks can be nested up to 256 deep.

## Making it fast

- Prefer one flat array to an array of arrays when the rows have the same length: `g[y * w + x]`.
- Pass arrays as parameters: it costs nothing. Copy only what you keep.
- Pieces of text up to 15 bytes never allocate memory.
- `for x in split(s, sep)` and `for w in fields(s)` read one piece at a time and never build the array: write them directly in the `for`.
- Build a long text with `s = s + piece`, also one character at a time: it grows in place.
- Loops over `0..n` with simple indexes run without bounds or overflow checks: the compiler proves them once, before the loop.
- Work with numbers that are never negative when you can: `%` and `/` are then cheaper, and more overflow checks disappear.
- `print` to a file or a pipe is written in blocks: printing many lines is cheap, there is no need to join them first.
- Release builds need LLVM 23 installed. Without it `koli build` says so and uses the quick engine.
