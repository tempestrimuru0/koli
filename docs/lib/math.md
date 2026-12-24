# math

Floating point functions and integer mathematics, the counterpart of the `f64` methods of Rust and of the crates `num-integer` and `num-traits`.

## Floating point

Native, also allowed in a `par for`: `sin cos tan asin acos atan exp ln log10 log2 floor ceil round trunc` (`f64 -> f64`), `atan2(y, x)` and `pow(x, y)`. Angles are in radians, `round` rounds halves away from zero. `pi()` and `e()` return the constants.

## Integers

| Signature | Meaning |
|---|---|
| `gcd(a: i64, b: i64) -> i64` | never negative; stops if the result is 2^63 |
| `lcm(a: i64, b: i64) -> i64` | never negative; stops if it does not fit |
| `powi(base: i64, power: i64) -> i64` | `power >= 0`; stops on overflow |
| `pow_mod(base: i64, power: i64, m: i64) -> i64` | exact, in 0..m, for every `m > 0`; `power >= 0` |
| `isqrt(n: i64) -> i64` | exact integer square root, `n >= 0` |
| `clamp(x: i64, lo: i64, hi: i64) -> i64` | stops if `lo > hi` |
| `clamp_f64(x: f64, lo: f64, hi: f64) -> f64` | stops if not `lo <= hi` |
| `sign(x: i64) -> i64` | -1, 0 or 1 |
| `is_prime(n: i64) -> bool` | deterministic Miller-Rabin, correct for every `i64` |

`pow_mod` is fastest when `m` is odd or at most 3037000499; a larger even `m` is about ten times slower.

## Example

```koli
use math

fn main() {
    print(math.cos(math.pi()))
    print(math.gcd(84, 30))
    print(math.lcm(4, 6))
    print(math.powi(3, 20))
    print(math.pow_mod(2, 1000000000000000000, 1000000000000000009))
    print(math.isqrt(9223372036854775807))
    print(math.is_prime(9223372036854775783))
    print(math.clamp(42, 0, 10))
}
```

```output
-1.0
6
12
3486784401
777343750000000007
3037000499
true
10
```
