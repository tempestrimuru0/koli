#!/bin/sh
# Installs koli for the current user on Linux x86-64. No administrator rights.
#   curl -fsSL https://raw.githubusercontent.com/tempestrimuru0/koli/main/install.sh | sh
# KOLI_DIR changes the folder; KOLI_NO_PATH=1 puts no link in ~/.local/bin.
# KOLI_URL takes the package from another address.
set -eu

fail() {
    echo "koli: $1" >&2
    exit 1
}

# Everything is in a function, so that a script downloaded in part does nothing.
main() {
    [ "$(uname -s)" = Linux ] || fail "this installer is for Linux; on Windows use install.ps1"
    [ "$(uname -m)" = x86_64 ] || fail "koli is only for x86-64, this computer is $(uname -m)"
    getconf GNU_LIBC_VERSION >/dev/null 2>&1 || fail "koli needs a system with glibc (2.35 or newer)"

    dir=${KOLI_DIR:-$HOME/.local/share/koli}
    # The link must not depend on the current folder.
    case $dir in
        /*) ;;
        *) dir=$PWD/$dir ;;
    esac
    url=${KOLI_URL:-https://github.com/tempestrimuru0/koli/releases/latest/download/koli-linux-x64.tar.gz}

    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM

    echo "Downloading koli..."
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL "$url" -o "$tmp/koli.tar.gz" || fail "cannot download $url"
    elif command -v wget >/dev/null 2>&1; then
        wget -q "$url" -O "$tmp/koli.tar.gz" || fail "cannot download $url"
    else
        fail "curl or wget is needed"
    fi
    mkdir "$tmp/files"
    tar -xzf "$tmp/koli.tar.gz" -C "$tmp/files" || fail "the package is damaged"
    [ -f "$tmp/files/koli" ] || fail "the package has no koli program"

    mkdir -p "$dir"
    # A running program cannot be overwritten, but it can be removed.
    rm -f "$dir/koli"
    cp -R "$tmp/files/." "$dir/"
    chmod 755 "$dir/koli"
    echo "koli is installed in $dir"

    command="\"$dir/koli\""
    if [ "${KOLI_NO_PATH:-}" != 1 ]; then
        bin=$HOME/.local/bin
        mkdir -p "$bin"
        if [ -e "$bin/koli" ] && [ ! -L "$bin/koli" ]; then
            fail "$bin/koli already exists and is not a link: it was not changed"
        fi
        rm -f "$bin/koli"
        ln -s "$dir/koli" "$bin/koli"
        case ":$PATH:" in
            *":$bin:"*) command=koli ;;
            *) echo "$bin is not in your PATH: add it, for example with
  export PATH=\"\$HOME/.local/bin:\$PATH\"
in ~/.profile, and open a new terminal." ;;
        esac
    fi
    echo "Try it: $command run \"$dir/examples/sudoku.koli\""
    echo "Guide to give to your AI: $dir/AI-GUIDE.md"
}

main
