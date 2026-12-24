# For AI agents

- To **write koli code**, read `docs/AI-GUIDE.md` first. It is short and covers the whole language. koli is not Rust: there are no methods, no `;`, no imports.
- After writing a program run `koli check --json FILE`, fix every error, then `koli run FILE`. Each error has a stable code, a position and often a `help` with the text to paste.
- To **change the compiler**: `cargo test --release`, `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check` must be clean. With LLVM 23 installed, also run the tests with `KOLI_ENGINE=llvm`.
- Every language rule has accepted and rejected programs in `tests/ok`, `tests/err` and `tests/trap`.
- Code comments and compiler messages are in Italian.
