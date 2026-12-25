# percent

Percent-encoding and form encoding, the counterpart of Rust's `percent-encoding` 2.3.2 and `form_urlencoded` 1.2.3 crates. Strings are bytes: every position and every length counts bytes, and the functions work on any byte, not only on UTF-8.

Write `use percent`. The functions are called as `percent.name(...)`.

## Types and functions

```
struct Field { name: str, value: str }

encode(s: str, also: str) -> str            bytes below 0x20, 0x7F and above 0x7F, and the bytes of `also`, as %XX
encode_component(s: str) -> str             everything except A-Z a-z 0-9 - _ . ! ~ * ' ( )
decode(s: str) -> str                       %XX back to bytes; a % not followed by two hex digits stays
parse_form(s: str) -> [Field]               a=1&b=2 into pairs, decoded
write_form(pairs: [Field]) -> str           pairs into a=1&b=2, encoded
```

- `encode` writes `%XX` in upper case, as Rust does. It does not escape `%` unless `also` lists it.
  `also` is a string of ASCII bytes; the Rust sets are written out in full. `CONTROLS` is `""`, and
  `NON_ALPHANUMERIC` is `` !"#$%&'()*+,-./:;<=>?@[\]^_`{|}~ ``. Bytes above 0x7F in `also` have no effect.
- `decode` accepts `%XX` in upper and lower case. Its result is bytes, which need not be UTF-8
  (`percent_decode` in Rust returns bytes too).
- `parse_form` skips empty pieces (`a=1&&b`), gives an empty value to a piece without `=`, cuts each
  piece at its first `=`, and turns `+` into a space. A name or value that is not valid UTF-8 becomes
  U+FFFD, one per bad sequence, as `String::from_utf8_lossy` does.
- The parameter of `write_form` is called `pairs`: `fields` is a built-in name in koli.
- `write_form` writes `=` even when the value is empty, so an empty pair is `name=`. Names and values
  are encoded as in HTML forms: a space is `+`, and every byte except `*`, `-`, `.`, `_`, A-Z, a-z and
  0-9 is `%XX`.

## Differences from the crates

- `encode` takes the set as a string of bytes instead of an `AsciiSet` constant: there is no static set and no `add`.
- Not present: `percent_encode_byte`, `utf8_percent_encode`, `percent_decode_str`, the `Cow` and iterator
  return types (every function returns the whole result), `decode_utf8` and `decode_utf8_lossy`
  (`decode` returns bytes), and the `form_urlencoded` `Serializer`, `byte_serialize`, `append_key_only`
  and encoding overrides.
- Every function makes one pass over its input. Five inputs of about 100 KB (encode, encode_component,
  decode, parse_form, write_form) ran together in 0.16 s.
- `parse_form` returns a list of `Field`, not an iterator.

## Example

```koli
use percent

fn main() {
    print(percent.encode("100% sure: é", ""))
    print(percent.encode("a b/c?", " /?"))
    print(percent.encode_component("a b/c?d=é"))
    print(percent.decode("caf%C3%A9%20au%20lait %zz"))
    let pairs = percent.parse_form("q=koli+lang&lang=%C3%A9t%C3%A9&bad=%FF&empty")
    for f in pairs {
        print(f.name, " -> ", f.value)
    }
    print(percent.write_form([percent.Field(name: "foo", value: "bar & baz"), percent.Field(name: "saison", value: "Été+hiver")]))
}
```

```output
100% sure: %C3%A9
a%20b%2Fc%3F
a%20b%2Fc%3Fd%3D%C3%A9
café au lait %zz
q -> koli lang
lang -> été
bad -> �
empty -> 
foo=bar+%26+baz&saison=%C3%89t%C3%A9%2Bhiver
```
