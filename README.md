# koli

A small compiled programming language made to be **written by AI models**: one obvious way to write each thing, errors a model can fix, and native code that keeps up with Rust.

```koli
fn first(words: [str], start: str) -> str? {
    for w in words {
        if starts_with(w, start) { return w }
    }
    return none
}

fn main() {
    let words = fields("red green blue")
    print(first(words, "g") else "nothing")
}
```

- **Safe by default.** Memory is safe without a garbage collector and without lifetimes to write. Overflow, bad indexes and division by zero always stop the program with a position, also in release builds.
- **Parallel without races.** `par for` gives the same result on every run.
- **Two engines.** `koli run` starts in milliseconds; `koli build` makes a standalone, optimized Windows program of about 400 KB.
- **Errors for machines.** Stable codes, exact positions, `--json`, and often the text to paste.

> Version 0.1 is a young language built in a few days. Use it for experiments, not for production.

## Teach it to an AI

Give the model [docs/AI-GUIDE.md](docs/AI-GUIDE.md): it covers the whole language and every example in it is tested. Coding agents find the instructions through [AGENTS.md](AGENTS.md).

## Install

You need [Rust](https://rustup.rs) (tested with 1.100.1). For optimized builds also install LLVM 23 (`winget install LLVM.LLVM` on Windows).

```
cargo build --release
target/release/koli run examples/sudoku.koli
target/release/koli build examples/sudoku.koli -o sudoku.exe
```

| | Windows x64 | Linux x64 |
|---|---|---|
| `koli run` | yes | yes |
| `koli run --llvm`, `koli build` | yes | not yet |

## Speed

On 20 small programs koli is **slightly faster than Rust on average**: 1.05x on a cloud server and 1.03x on a laptop, measured on 24 December 2026. Some programs are slower.

| Average of 20 programs, 1.00 = Rust `-C opt-level=3` | Intel Xeon 2.2 GHz (Google Colab) | Intel i5-1235U |
|---|---|---|
| **koli** | **1.05** | **1.03** |
| Rust with the extra LLVM option that koli uses | 1.05 | 0.98 |

That option (`-x86-branches-within-32B-boundaries`) is on by default in koli and off in Rust. With it, Rust is as fast as koli on that server. Hand-tuned Rust can be faster than both.

<details><summary>Program by program</summary>

| Program | Xeon | i5 |
|---|---|---|
| fib | 1.57 | 1.47 |
| dijkstra | 1.39 | 1.34 |
| quicksort | 1.21 | 1.00 |
| particles | 1.18 | 1.12 |
| words | 1.18 | 1.32 |
| sudoku | 1.17 | 1.06 |
| spectral | 1.16 | 1.02 |
| fannkuch | 1.05 | 1.08 |
| mandel_par | 1.03 | 0.98 |
| vm | 1.03 | 1.01 |
| nbody | 1.02 | 1.01 |
| nqueens | 1.01 | 0.94 |
| matmul | 0.99 | 1.01 |
| lu | 0.97 | 0.95 |
| sieve | 0.95 | 0.92 |
| hashtable | 0.94 | 0.98 |
| levenshtein | 0.93 | 0.85 |
| ntt | 0.85 | 1.04 |
| collatz | 0.80 | 0.91 |
| kmer | 0.79 | 0.86 |

Differences under 10% are close to the noise of the measurement.
</details>

How it is measured: the same algorithm in both languages, sizes read from standard input, processor time of the whole process, best of 9 rounds on the server and 7 on the laptop, random order, results compared. Rust does not check integer overflow in this mode; koli always does. The server runs Linux, so there both Windows programs run under Wine; Rust compiled for Linux gives the same average.

Run it yourself on Windows: `python bench/race.py target/release/koli.exe`. The programs are in [bench/gara](bench/gara).

## What is missing

koli does not do everything Rust does. Not there yet: hash maps, types that contain themselves, files and program arguments, functions as values, generics, modules, calls to C libraries, optimized builds on Linux, macOS, ARM. Compiler messages and code comments are in Italian for now.

## Tests

`cargo test --release` runs about 700 small programs, plus random programs whose results must be the same with and without optimizations. Set `KOLI_ENGINE=llvm` to run them on the optimizing engine.
