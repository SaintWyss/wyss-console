#!/usr/bin/env bash
# Leaves in "$1" the package of Linux: the programs built, install.sh and the licences.
# Runs on x86_64 with the glibc checked below and GTK 4.14 or later.
set -euo pipefail
export LC_ALL=C
out=${1:?usage: package-linux.sh <folder>}
: "${WYSS_GHOSTTY_LICENSE:?LICENSE of the checkout of Ghostty}"
newest_glibc=2.39 # Ubuntu 24.04
mkdir -p -- "$out"; out=$(realpath -- "$out")
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
# No path of the computer that builds, and no instruction only its processor has.
export RUSTFLAGS="--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=$PWD=/wyss -C target-cpu=x86-64"
export WYSS_PACKAGE=1
cargo build --release --offline --locked --bins
cargo build --release --offline --locked --manifest-path remote/Cargo.toml
version=$(sed -nE '0,/^version = "(.*)"/s//\1/p' Cargo.toml)
name="wyss-console-$version-linux-x86_64"
work=$(mktemp -d); trap 'rm -r -- "$work"' EXIT
to="$work/$name"
mkdir -p -- "$to/bin" "$to/lib" "$to/licenses"
install -m 755 -- "$CARGO_TARGET_DIR/release/"wyss-{console,host,screen,remote} "$to/bin/"
install -m 755 -- third_party/ghostty/lib/libghostty-vt.so.0 "$to/lib/"
install -m 755 -- install.sh "$to/"
touch -- "$to/.wyss-package"
# Linked phones update themselves from the computer: see mobile/build.sh.
[[ -f mobile/build/arm64-v8a/version ]] || { echo "package-linux.sh: run mobile/build.sh first" >&2; exit 1; }
mkdir -- "$to/app"
install -m 644 -- mobile/build/arm64-v8a/{wyss-console.apk,version} "$to/app/"
for f in "$to"/bin/* "$to"/lib/*; do
    needs=$(objdump -T "$f" | grep -oE 'GLIBC_[0-9.]+' | sed 's/GLIBC_//' | sort -Vu | tail -1)
    [[ $(printf '%s\n' "$needs" "$newest_glibc" | sort -V | tail -1) == "$newest_glibc" ]] ||
        { echo "package-linux.sh: ${f##*/} needs glibc $needs" >&2; exit 1; }
done
cp -- LICENSE THIRD-PARTY.md "$to/licenses/"
cp -- "$WYSS_GHOSTTY_LICENSE" "$to/licenses/ghostty.txt"
for manifest in Cargo.toml remote/Cargo.toml; do
    cargo metadata --offline --locked --format-version 1 --filter-platform x86_64-unknown-linux-gnu --manifest-path "$manifest" |
        python3 -I tools/crate-licenses.py "$to/licenses/rust"
done
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime=@0 -C "$work" -czf "$out/wyss-console-linux-x86_64.tar.gz" "$name"
