# json

JSON (RFC 8259) for koli, the counterpart of the Rust crate `serde_json`.

A `Doc` is an arena. A node is an `i64` index; containers refer to their children by index.

## Functions

```
new() -> Doc                          empty document
parse(s: str) -> Doc!                 parse one JSON value
root(d: Doc) -> i64                   parsed value or last node added (-1 if empty)
kind(d: Doc, node: i64) -> str        "null" "bool" "int" "float" "str" "array" "object"
get(d: Doc, node: i64, name: str) -> i64?     object member
at(d: Doc, node: i64, i: i64) -> i64?         array element or i-th member value
size(d: Doc, node: i64) -> i64                elements or members, 0 for scalars
key(d: Doc, node: i64, i: i64) -> str?        i-th key of an object
as_i64(d: Doc, node: i64) -> i64?
as_f64(d: Doc, node: i64) -> f64?             also from int
as_str(d: Doc, node: i64) -> str?
as_bool(d: Doc, node: i64) -> bool?
write(d: Doc, node: i64) -> str               compact JSON
quote(s: str) -> str                          quoted and escaped string
add_null(d: mut Doc) -> i64
add_bool(d: mut Doc, v: bool) -> i64
add_i64(d: mut Doc, v: i64) -> i64
add_f64(d: mut Doc, v: f64) -> i64            NaN and infinities become null
add_str(d: mut Doc, v: str) -> i64
add_array(d: mut Doc, items: [i64]) -> i64
add_object(d: mut Doc, keys: [str], values: [i64]) -> i64
```

## Behaviour

- Integers that fit in `i64` stay exact. Other numbers are `f64`; a number too large for `f64` is an error.
- Errors end with `at line L, column C`; the column counts bytes, from 1.
- At most 512 nested arrays and objects when parsing. `write` has no limit.
- Strings must be valid UTF-8 without raw control characters; lone surrogates are rejected.
- Object members keep their order. Duplicate keys are all kept (`size`, `key`, `at`, `write`); `get` returns the last one.
- `at` and `key` take constant time. `get` is linear in the number of members.
- A node index outside the document stops the program.

## Example

```koli
use json

fn main() {
    let d = json.parse("{\"name\":\"koli\",\"tags\":[\"a\",\"b\"],\"stars\":5}") else err {
        print(err)
        return
    }
    let top = json.root(d)
    let tags = json.get(d, top, "tags") else -1
    let stars = json.get(d, top, "stars") else -1
    print(json.size(d, tags), " tags, ", json.as_i64(d, stars) else 0, " stars")
    print(json.write(d, top))

    var out = json.new()
    let ok = json.add_bool(mut out, true)
    let pi = json.add_f64(mut out, 3.14)
    let both = json.add_object(mut out, ["ok", "pi"], [ok, pi])
    print(json.write(out, both))

    json.parse("[1,\n 2,]") else err {
        print(err)
        return
    }
}
```

```output
2 tags, 5 stars
{"name":"koli","tags":["a","b"],"stars":5}
{"ok":true,"pi":3.14}
expected a value at line 2, column 4
```
