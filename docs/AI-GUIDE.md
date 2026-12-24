# Writing koli: a guide for AI models

This page is all you need to write correct koli. Every example here is compiled and run by the test `tests/guide.rs`. Give this file to a model as context before asking it for koli code.

## The rules that matter most

1. One statement per line, no `;`. A block with a single statement may stay on one line: `if x < 0 { return 0 }`.
2. A program starts at `fn main() { }`. There are no methods, macros, generics, closures or exceptions.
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
koli build FILE -o OUT.exe   standalone optimized program (Windows x64)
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

## Using other files

`use json` uses a library included in koli, `use "shapes.koli"` a file next to the one that says it. Both go before every other declaration. Names are written `module.name`: `shapes.area(c)`, `shapes.Circle(r: 1.0)`. There is no `as`, and no private names. `koli check --lib FILE` checks a file that has no `main`.

## Calling Rust

```koli
extern "words" {
    fn find_all(pattern: str, text: str) -> [str]!
}
```

`words` is a folder next to the file: a Rust crate of type `cdylib` that uses `koli-ffi` (`rust/koli-ffi` in the koli repository, with `koli_ffi::export! { fn ... }`), or a ready `words.dll` (`libwords.so` on Linux). koli builds the crate with `cargo`, and `koli build` copies the library next to the program. Parameters: `i64 f64 bool str [i64] [f64] [str]`, without `mut` or `own`. Returns: the same, `T?`, `T!`, `-> !` or nothing. `extern` calls are not allowed in a `par for`. See `examples/rust-regex`.

## Counting without a map

koli has no hash map yet. Sort, then walk equal neighbours: it is fast and always in order.

```koli
fn main() {
    var words = fields("the cat and the dog and the bird")
    sort(mut words)
    var i = 0
    while i < len(words) {
        var j = i
        while j < len(words) and words[j] == words[i] {
            j += 1
        }
        print(words[i], " ", j - i)
        i = j
    }
}
```

```output
and 2
bird 1
cat 1
dog 1
the 3
```

For small whole numbers use an array as a table: `count[x] += 1`. To sort by something else, sort an array of `str` or `i64` keys built for the purpose.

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

## Making it fast

- Prefer one flat array to an array of arrays when the rows have the same length: `g[y * w + x]`.
- Pass arrays as parameters: it costs nothing. Copy only what you keep.
- Pieces of text up to 15 bytes never allocate memory.
- Loops over `0..n` with simple indexes run without bounds or overflow checks: the compiler proves them once, before the loop.
- Release builds need LLVM 23 installed. Without it `koli build` says so and uses the quick engine.
