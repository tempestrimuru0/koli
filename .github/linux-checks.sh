#!/bin/sh
# Checks of a release build on Linux: the Rust example, also as a program moved
# with its library, the versions of glibc needed and the installer.
set -eu
root=$PWD
koli=$root/target/release/koli
work=$(mktemp -d)

echo "== the Rust example, run and built"
"$koli" run examples/rust-regex/main.koli | tee "$work/run.out"
grep -q '^has a date: true$' "$work/run.out"
mkdir "$work/built" "$work/empty"
"$koli" build --fast examples/rust-regex/main.koli -o "$work/built/orders"
test -x "$work/built/orders"
test -f "$work/built/libwords.so"
mv "$work/built" "$work/moved"
(cd "$work/empty" && env -i "$work/moved/orders") | diff "$work/run.out" -

echo "== libraries and versions of glibc"
"$koli" build --fast examples/sudoku.koli -o "$work/sudoku"
for file in "$koli" "$work/sudoku"; do
    echo "$file"
    readelf -d "$file" | grep NEEDED
    max=$(objdump -T "$file" | grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//' | sort -uV | tail -n 1)
    echo "newest glibc symbol version: $max"
    # Nothing newer than the glibc of the build system.
    test "$(printf '%s\n2.35\n' "$max" | sort -V | tail -n 1)" = 2.35
done
# A program made by koli needs nothing but glibc.
if readelf -d "$work/sudoku" | grep NEEDED | grep -vE '\[(libc|libm|libdl|libpthread)\.so|\[ld-linux'; then
    echo "a built program needs a library that is not part of glibc" >&2
    exit 1
fi

echo "== the package and the installer"
sh .github/package.sh
ls -l koli-linux-x64.tar.gz
tar -tzf koli-linux-x64.tar.gz | sort
export KOLI_URL="file://$root/koli-linux-x64.tar.gz"
mkdir "$work/home"
# Twice: installing over an existing copy must work.
HOME="$work/home" sh install.sh
HOME="$work/home" sh install.sh | tee "$work/install.out"
grep -q 'is not in your PATH' "$work/install.out"
installed=$work/home/.local/share/koli
test -L "$work/home/.local/bin/koli"
test -f "$installed/AI-GUIDE.md"
test -f "$installed/LICENSE.txt"
test -f "$installed/THIRD-PARTY.md"
(cd "$work/empty" && "$work/home/.local/bin/koli" run "$installed/examples/rust-regex/main.koli") | diff "$work/run.out" -
HOME="$work/home2" KOLI_DIR="$work/other place" KOLI_NO_PATH=1 sh install.sh
test -x "$work/other place/koli"
test ! -e "$work/home2/.local/bin/koli"
rm -rf "$work" koli-linux-x64.tar.gz
