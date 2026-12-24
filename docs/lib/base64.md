# base64

Base64 (RFC 4648) for any bytes held in a `str`, the counterpart of the Rust crate `base64`.

| Signature | Meaning |
|---|---|
| `encode(s: str) -> str` | standard alphabet, padded |
| `decode(s: str) -> str!` | standard alphabet, padding required |
| `encode_url(s: str) -> str` | alphabet with `-` and `_`, no padding |
| `decode_url(s: str) -> str!` | alphabet with `-` and `_`, no padding accepted |

Decoding is strict. Errors are `invalid length N`, `invalid padding at byte I`, `invalid character at byte I` (white space included) and `non-zero trailing bits at byte I`. Positions start at 0.

## Example

```koli
use base64

fn main() {
    print(base64.encode("hello?>"))
    print(base64.encode_url("hello?>"))
    let text = base64.decode("aGVsbG8/Pg==") else err {
        print(err)
        return
    }
    print(text)
    base64.decode("aGVsbG8") else err {
        print(err)
    }
}
```

```output
aGVsbG8/Pg==
aGVsbG8_Pg
hello?>
invalid length 7
```
