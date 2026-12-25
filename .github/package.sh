#!/bin/sh
# Builds koli-linux-x64.tar.gz in the current folder, from a release build that is
# already in target/release. Used by the CI and release workflows.
set -eu
pkg=$(mktemp -d)
cp target/release/koli "$pkg/koli"
cp docs/AI-GUIDE.md "$pkg/AI-GUIDE.md"
cp LICENSE "$pkg/LICENSE.txt"
cp THIRD-PARTY.md "$pkg/THIRD-PARTY.md"
# Only the committed files: no build folders.
git archive HEAD examples rust/koli-ffi | tar -xf - -C "$pkg"
chmod 755 "$pkg" "$pkg/koli"
tar -czf koli-linux-x64.tar.gz --owner=0 --group=0 -C "$pkg" .
rm -rf "$pkg"
