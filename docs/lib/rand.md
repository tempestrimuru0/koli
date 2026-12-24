# rand

Pseudo-random numbers, the counterpart of Rust's `rand` crate. The generator is xoshiro256** with its state
expanded from the seed by splitmix64 (the same as `Xoshiro256StarStar::seed_from_u64` in `rand_xoshiro`).
The same seed always gives the same sequence.

**Not for passwords, keys, tokens or anything an attacker must not guess.**

```koli
struct Rng { a: i64, b: i64, c: i64, d: i64 }

fn new(seed: i64) -> Rng
fn next(r: mut Rng) -> i64                       // 64 random bits, may be negative
fn below(r: mut Rng, n: i64) -> i64              // 0 <= x < n, without bias; panics if n <= 0
fn between(r: mut Rng, from: i64, to: i64) -> i64 // from <= x < to; panics if to <= from
fn unit(r: mut Rng) -> f64                       // [0, 1), 53 random bits
fn chance(r: mut Rng, p: f64) -> bool            // true with probability p
fn shuffle(r: mut Rng, a: mut [i64])
```

One statement cannot pass the same generator twice: draw into a `let` first, as below.

## Example

```koli
use rand

fn main() {
    var r = rand.new(42)
    let roll = rand.below(mut r, 100)
    let offset = rand.between(mut r, -5, 5)
    print(roll, " ", offset)
    var cards = [1, 2, 3, 4, 5]
    rand.shuffle(mut r, mut cards)
    for c in cards {
        print(c)
    }
}
```

Output:

```
71 -4
2
4
3
1
5
```
