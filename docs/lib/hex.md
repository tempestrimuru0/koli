# hex

Hexadecimal text for any bytes held in a `str`, the counterpart of the Rust crate `hex`.

| Signature | Meaning |
|---|---|
| `encode(s: str) -> str` | two lowercase digits for each byte |
| `decode(s: str) -> str!` | accepts lowercase and uppercase digits |

Errors are `odd length N` and `invalid character at byte I`. Positions start at 0.

## Example

```koli
use hex

fn main() {
    print(hex.encode("koli"))
    let text = hex.decode("6B6F6c69") else err {
        print(err)
        return
    }
    print(text)
    hex.decode("6b6g") else err {
        print(err)
    }
}
```

```output
6b6f6c69
koli
invalid character at byte 3
```
