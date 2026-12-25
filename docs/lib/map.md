# map

Hash maps, the counterpart of Rust's `std::collections::HashMap`, with `i64` values: `map.Text` has `str`
keys and `map.Int` has `i64` keys.

```koli
fn text() -> Text                          fn int() -> Int
fn set(m: mut Text, key: str, value: i64)  fn set_int(m: mut Int, key: i64, value: i64)
fn get(m: Text, key: str) -> i64?          fn get_int(m: Int, key: i64) -> i64?
fn has(m: Text, key: str) -> bool          fn has_int(m: Int, key: i64) -> bool
fn add(m: mut Text, key: str, amount: i64) fn add_int(m: mut Int, key: i64, amount: i64)
fn remove(m: mut Text, key: str) -> bool   fn remove_int(m: mut Int, key: i64) -> bool
fn size(m: Text) -> i64                    fn size_int(m: Int) -> i64
fn keys(m: Text) -> [str]                  fn keys_int(m: Int) -> [i64]
```

- `add` adds `amount` to the value of the key, or creates the key with `amount`.
- `keys` gives the keys in insertion order. Setting a key again keeps its place; a key that is removed and
  added again goes to the end.
- The result of `remove` must be used: `let found = map.remove(mut m, "x")`.
- A map cannot be passed with `mut` and read in the same statement: put the result of `remove` in a `let` first.
- To keep other data for each key, store it in an array and keep the position as the value.
- Open addressing, capacity a power of two, grown automatically. Every map mixes a random seed of its own
  into the hash, so keys that collide in one run do not in the next. It is **not a cryptographic hash** like
  the SipHash of Rust's `HashMap`: do not count on it against keys chosen by an attacker.

## Counting words

```koli
use map

fn main() {
    var seen = map.text()
    for word in fields("to be or not to be") {
        map.add(mut seen, word, 1)
    }
    for word in map.keys(seen) {
        print(word, " ", map.get(seen, word) else 0)
    }
}
```

Output:

```
to 2
be 2
or 1
not 1
```

## An index into an array of structs

```koli
use map

struct User {
    id: i64,
    name: str,
}

fn main() {
    let users = [User(id: 4096, name: "ann"), User(id: 8192, name: "bob")]
    var by_id = map.int()
    for i, u in users {
        map.set_int(mut by_id, u.id, i)
    }
    if let i = map.get_int(by_id, 8192) {
        print(users[i].name)
    }
    print(map.has_int(by_id, 1), " ", map.size_int(by_id))
}
```

Output:

```
bob
false 2
```
