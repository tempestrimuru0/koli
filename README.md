# koli

A small compiled programming language made to be **written by AI models**: one obvious way to write each thing, errors a model can fix, and fast native code.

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
- **Two engines.** `koli run` starts in milliseconds; `koli build` makes a standalone, optimized program for Windows or Linux, of about 400 KB.
- **Libraries included.** JSON, CSV, maps, hashes, random numbers, files and more: `use json` and nothing to download.
- **Rust crates.** Call any Rust crate through a few lines of Rust.
- **Errors for machines.** Stable codes, exact positions, `--json`, and often the text to paste.

> Version 0.2 is a young language built in a few days. Use it for experiments, not for production.

## Install

| | Windows x64 | Linux x64 (glibc 2.35 or newer) |
|---|---|---|
| `koli run` | yes | yes |
| `koli run --llvm`, optimized `koli build` | with LLVM 23 | with LLVM 23 |
| `koli build` | yes | yes |
| `extern` (Rust crates) | yes | yes |

### Windows

Paste this in PowerShell:

```powershell
irm https://raw.githubusercontent.com/tempestrimuru0/koli/main/install.ps1 | iex
```

It needs no administrator rights and nothing else on the computer. It puts koli in `%LOCALAPPDATA%\Programs\koli` and adds that folder to your `PATH`; open a new terminal afterwards. Or download the zip from [Releases](https://github.com/tempestrimuru0/koli/releases/latest) and run `koli.exe` from any folder. The program is not signed, so Windows may ask for confirmation. For the fastest programs also install LLVM 23 (`winget install LLVM.LLVM`). Without it `koli build` uses the quick engine.

### Linux

```sh
curl -fsSL https://raw.githubusercontent.com/tempestrimuru0/koli/main/install.sh | sh
```

It needs no `sudo`. It puts koli in `~/.local/share/koli` with a link in `~/.local/bin`, and says so if that folder is not in your `PATH`. `KOLI_DIR` changes the folder, `KOLI_NO_PATH=1` makes no link.

For the fastest programs also install LLVM 23: the package `libllvm23` from [apt.llvm.org](https://apt.llvm.org). Without it `koli build` uses the quick engine.

### First program

Write a file `hello.koli`:

```koli
fn main() {
    print("hello")
}
```

```
koli run hello.koli                   run it
koli check hello.koli                 only look for errors
koli build hello.koli -o hello.exe    make a program to give to others (Linux: -o hello)
```

## Teach it to an AI

No model knows koli yet: give it the guide, [AI-GUIDE.md](docs/AI-GUIDE.md), which covers the whole language. The installer also puts a copy next to `koli.exe`.

- **Agents that can run commands** (Claude Code, Cursor, Codex and others): install koli, then say *"Read https://raw.githubusercontent.com/tempestrimuru0/koli/main/docs/AI-GUIDE.md and write a koli program that ... Check it with `koli check --json` and run it."* The agent fixes its own errors from the compiler messages.
- **Chats**: attach `AI-GUIDE.md`, ask for the program, save the answer in a `.koli` file and run it yourself.

To make a project always use koli, copy the guide into it and name it in `AGENTS.md` or `CLAUDE.md`.

## Libraries

[`text`](https://github.com/tempestrimuru0/koli-text) [`map`](https://github.com/tempestrimuru0/koli-map) [`heap`](https://github.com/tempestrimuru0/koli-heap) [`json`](https://github.com/tempestrimuru0/koli-json) [`csv`](https://github.com/tempestrimuru0/koli-csv) [`base64`](https://github.com/tempestrimuru0/koli-base64) [`hex`](https://github.com/tempestrimuru0/koli-hex) [`hash`](https://github.com/tempestrimuru0/koli-hash) [`rand`](https://github.com/tempestrimuru0/koli-rand) [`math`](https://github.com/tempestrimuru0/koli-math) [`fs`](https://github.com/tempestrimuru0/koli-fs) [`env`](https://github.com/tempestrimuru0/koli-env) [`time`](https://github.com/tempestrimuru0/koli-time) [`io`](https://github.com/tempestrimuru0/koli-io) [`bigint`](https://github.com/tempestrimuru0/koli-bigint) [`strsim`](https://github.com/tempestrimuru0/koli-strsim) [`glob`](https://github.com/tempestrimuru0/koli-glob) [`semver`](https://github.com/tempestrimuru0/koli-semver) [`percent`](https://github.com/tempestrimuru0/koli-percent) are inside koli: `use json` and nothing to download. The links go to the repository of each one.

```koli
use fs
use json

fn main() {
    let d = try json.parse(try fs.read_file("package.json"))
    let name = json.get(d, json.root(d), "name") else return
    print(json.as_str(d, name) else "?")
}
```

To use a crate written in Rust see [Calling Rust crates](docs/AI-GUIDE.md#calling-rust-crates) the crate [koli-ffi](https://github.com/tempestrimuru0/koli-ffi) and the example [koli-regex](https://github.com/tempestrimuru0/koli-regex).

## Build from source

With [Rust](https://rustup.rs) (tested with 1.100.1): `cargo build --release`, then `target/release/koli`.

## What is missing

Not there yet: types that contain themselves, functions as values, generics (so `map` holds `i64` values), network libraries, a package manager, macOS, ARM, Linux without glibc (musl). Comments in the source code are in Italian for now.

## Limits on Linux

- A program made by `koli build` needs glibc, nothing else; it is built against the glibc of the computer that built koli (the released package: 2.35).
- The compiled code is kept at the end of the file: `strip` removes it. A stripped or truncated program says so and stops.
- With `extern`, give the program together with its `.so` files.

## Tests

`cargo test --release` runs about 700 small programs, plus random programs whose results must be the same with and without optimizations. Set `KOLI_ENGINE=llvm` to run them on the optimizing engine.

## License

[MIT](LICENSE)
