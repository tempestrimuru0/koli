# hash

SHA-256, HMAC-SHA-256, CRC-32 and FNV-1a over the bytes of a `str`, the counterpart of the Rust crates `sha2`, `hmac`, `crc32fast` and `fnv`.

| Signature | Result |
|---|---|
| `sha256(s: str) -> str` | 64 lowercase hexadecimal digits |
| `sha256_bytes(s: str) -> str` | the 32 raw bytes of the digest |
| `hmac_sha256(key: str, s: str) -> str` | 64 lowercase hexadecimal digits |
| `crc32(s: str) -> i64` | IEEE CRC-32, in 0..4294967295 |
| `fnv1a(s: str) -> i64` | 64-bit FNV-1a; values above 2^63 appear negative |

These functions are not written to run in constant time. To store passwords use a dedicated password hashing function, which this library does not offer.

SHA-256 and CRC-32 use the instructions that the processor has for them. Measured with `--llvm` on 128 MB, on one Windows x64 computer: SHA-256 about 1 GB/s, CRC-32 about 7 GB/s, FNV-1a about 0.4 GB/s. On a processor without those instructions SHA-256 and CRC-32 give the same results, several times slower.

## Example

```koli
use hash

fn main() {
    print(hash.sha256("hello"))
    print(hash.hmac_sha256("key", "hello"))
    print(hash.crc32("hello"))
    print(hash.fnv1a("hello"))
}
```

```output
2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824
9307b3b915efb5171ff14d8cb55fbcc798c6c0ef1456d66ded1a6aa723a58b7b
907060870
-6615550055289275125
```
