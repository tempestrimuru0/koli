#!/bin/sh
# Builds koli for a release: no path of this machine stays in the program.
set -eu
export RUSTFLAGS="--remap-path-prefix=$PWD=koli --remap-path-prefix=$HOME=home"
cargo build --release --locked
if grep -a -q -e "$PWD" -e "$HOME/" target/release/koli; then
    echo "the program contains paths of the build machine" >&2
    exit 1
fi
