#!/bin/sh
# Installs LLVM 23 (only the `libllvm23` package) from apt.llvm.org, after checking
# the fingerprint of the repository key.
set -eu
expected=6084F3CF814B57C1CF12EFD515CF4D18AF4F7421
key=$(mktemp)
curl -fsSL https://apt.llvm.org/llvm-snapshot.gpg.key -o "$key"
# The fingerprints of the primary keys in the file: exactly the expected one.
found=$(gpg --show-keys --with-colons "$key" |
    awk -F: '$1 == "pub" { primary = 1 } primary && $1 == "fpr" { print $10; primary = 0 }')
if [ "$found" != "$expected" ]; then
    echo "unexpected key of apt.llvm.org: $found" >&2
    exit 1
fi
sudo install -Dm644 "$key" /etc/apt/keyrings/apt.llvm.org.asc
. /etc/os-release
echo "deb [signed-by=/etc/apt/keyrings/apt.llvm.org.asc] https://apt.llvm.org/$VERSION_CODENAME/ llvm-toolchain-$VERSION_CODENAME-23 main" |
    sudo tee /etc/apt/sources.list.d/llvm23.list
sudo apt-get update -qq
sudo apt-get install -y -qq --no-install-recommends libllvm23
