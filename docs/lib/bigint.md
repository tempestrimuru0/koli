# bigint

Signed integers of any size. It is the counterpart of Rust's `num-bigint` crate (`BigInt`, version 0.4.8), with the same results and the same error messages for parsing and the same panics.

Numbers are stored in base 2^30, least significant digit first. Zero has no digits and is never negative.

## Types and functions

```
struct Big { negative: bool, digits: [i64] }   base 2^30; zero is false and []

from_i64(x: i64) -> Big
parse(s: str) -> Big!                           decimal, as "...".parse::<BigInt>()
parse_radix(s: str, radix: i64) -> Big?         as BigInt::parse_bytes; panics if radix is not in 2..=36
to_text(a: Big) -> str                          decimal
to_text_radix(a: Big, radix: i64) -> str        lowercase digits; panics if radix is not in 2..=36
add(a: Big, b: Big) -> Big
subtract(a: Big, b: Big) -> Big
multiply(a: Big, b: Big) -> Big
divide(a: Big, b: Big) -> Big                   rounds toward zero; panics "division by zero"
remainder(a: Big, b: Big) -> Big                sign of a; panics "division by zero"
div_floor(a: Big, b: Big) -> Big                rounds toward minus infinity; panics "division by zero"
mod_floor(a: Big, b: Big) -> Big                sign of b; panics "division by zero"
power(a: Big, n: i64) -> Big                    panics if n < 0
mod_pow(a: Big, e: Big, m: Big) -> Big          as BigInt::modpow; panics if e < 0 or m is zero
gcd(a: Big, b: Big) -> Big                      never negative; gcd(0, 0) is 0
isqrt(a: Big) -> Big                            rounded down; panics "square root is imaginary" if a < 0
as_i64(a: Big) -> i64?                          the value if it fits in i64 (-2^63 to 2^63-1), otherwise none
compare(a: Big, b: Big) -> i64                  -1, 0 or 1
absolute(a: Big) -> Big
negate(a: Big) -> Big
shift_left(a: Big, n: i64) -> Big               a times 2^n; panics if n < 0
shift_right(a: Big, n: i64) -> Big              divided by 2^n, rounded toward minus infinity (as >> on BigInt); panics if n < 0
bits(a: Big) -> i64                             bits of |a|; 0 for zero
```

Build values only with these functions: the digits must stay normalized (no zero digit at the top).

## Differences from the original

- **`to_i64` is called `as_i64`.** koli does not allow a library function named `to_i64`, because that is a built-in conversion. The name follows the same style as the `as_*` functions of `json`.
- Parsing has the same grammar as Rust: an optional `-` or `+`, digits, and `_` between digits. The errors are `cannot parse integer from empty string` and `invalid digit found in string`. `parse_radix` returns `none` where `BigInt::parse_bytes` returns `None`.
- Panic messages: `division by zero` (Rust says `attempt to divide by zero`); `negative exponent`; `negative shift amount`; `square root is imaginary`, `The radix must be within 2...36`, and the two `modpow` messages as in the original.
- There is no unsigned type and no `Display`, `FromStr` or operators: use the functions above.
- Size limits. `shift_left(0, n)` is zero for any `n` at once. For a number that is not zero, the result takes `n / 30` digits plus the digits of `a`: `shift_left(1, n)` for `n` = 4294967295 takes 0.7 ms, and `n` = 2^63-1 traps with "invalid length or out of memory". Work after the shift (`to_text`, `multiply`, ...) is linear or more in the size of the result. `shift_right` with a huge `n`, and `power` with base 0, 1 or -1 and a huge exponent, finish at once.
- Algorithms: schoolbook multiplication; division by Knuth's algorithm D (including the add-back step); text conversion in blocks of as many digits as fit below 2^30 (9 decimal digits, base 10^9) for the radixes other than 2, 4, 8, 16 and 32.
- Power-of-two radixes (2, 4, 8, 16, 32) are linear: `parse_radix` packs the bits of each digit into the 30-bit digits in one pass (a digit that crosses a 30-bit boundary is split between two digits), and `to_text_radix` reads the bits back with a bit buffer. Same errors, sign and `_` rules as the other radixes. The other radixes are quadratic.

## Example

```koli
use bigint

fn main() {
    let a = bigint.parse("123456789012345678901234567890") else { return }
    let b = bigint.parse("-987654321") else { return }
    print(bigint.to_text(bigint.multiply(a, b)))
    print(bigint.to_text(bigint.divide(a, b)), " ", bigint.to_text(bigint.remainder(a, b)))
    print(bigint.to_text(bigint.div_floor(a, b)), " ", bigint.to_text(bigint.mod_floor(a, b)))
    print(bigint.to_text(bigint.power(bigint.from_i64(2), 100)))
    print(bigint.to_text(bigint.isqrt(a)))
    print(bigint.to_text_radix(bigint.from_i64(255), 16))
    let e = bigint.parse("1000") else { return }
    print(bigint.to_text(bigint.mod_pow(bigint.from_i64(3), e, bigint.from_i64(1000000007))))
    let zero = bigint.parse("-0") else { return }
    print(bigint.to_text(zero), " ", bigint.compare(zero, bigint.from_i64(0)))
}
```

```output
-121932631124828532112482853211126352690
-124999998873437499901 574845669
-124999998873437499902 -412808652
1267650600228229401496703205376
351364182882014
ff
56888193
0 0
```

## How it was checked

- 7838 checks, most of them ported from the crate's own tests: sums, products, division with every combination of signs, `from_str_radix`, `>>` of negatives, `pow`, `gcd`, `modpow` up to 2048 bits, `sqrt`, round trips in radixes 2 to 36. The expected values come from the crate's test constants and assertions, not from koli. A sample of them runs with koli's own tests.
- More than 100000 random cases compared with the original crate: zero differences.
- 17 errors put into the library on purpose: the tests catch all of them.
- Not ported: the `_radix` text and hex, octal and binary formatting traits, `nth_root`, `cbrt`, `div_ceil`, `lcm`, bit operations, conversions to and from bytes and primitive types.
- Speed: `gcd` and `isqrt` of very large numbers are slower than the crate. `gcd` of two numbers of 50000 digits takes about 5 s, `isqrt` about 1 s.
