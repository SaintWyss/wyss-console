#!/usr/bin/env bash
# Builds libghostty-vt from the pinned Ghostty commit into third_party/ghostty (lib and headers).
# Usage: tools/build-ghostty-vt.sh ZIG GHOSTTY_CHECKOUT   (the first build downloads Zig packages)
set -euo pipefail
commit=83fb95624b0439ee660c2679b43b38c8b63769cd # v1.4.0
zig_version=0.17.0
die() { printf '%s: %s\n' "${0##*/}" "$*" >&2; exit 1; }
[[ $# == 2 ]] || die "uso: $0 ZIG CARPETA_DE_GHOSTTY"
zig=$(realpath -- "$1"); src=$(realpath -- "$2")
repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
[[ $("$zig" version) == "$zig_version" ]] || die "se necesita zig $zig_version"
[[ $(git -C "$src" rev-parse HEAD) == "$commit" ]] || die "Ghostty no está en $commit"
[[ -z $(git -C "$src" status --porcelain --untracked-files=no) ]] || die "Ghostty tiene cambios locales"
scratch="${WYSS_TEST_SCRATCH:-$HOME/.cache/wyss-build}"
mkdir -p -- "$scratch"
out=$(mktemp -d "$scratch/ghostty-vt.XXXXXX")
trap 'rm -rf -- "$out"' EXIT
# baseline: the same library has to run on every x86_64 machine it is copied to.
(cd -- "$src" && "$zig" build -Demit-lib-vt -Doptimize=ReleaseFast -Dcpu=baseline -Dstrip=true \
    -Dversion-string=1.4.0 --prefix "$out")
[[ -f "$out/lib/libghostty-vt.so.0" && -f "$out/include/ghostty/vt.h" ]] || die "la compilación no dejó la biblioteca"
strip --strip-unneeded -- "$out/lib/libghostty-vt.so.0" # -Dstrip does not reach the bundled C++ code
dest="$repo/third_party/ghostty"
rm -rf -- "$dest"
mkdir -p -- "$dest/lib" "$dest/include"
install -m 755 -- "$out/lib/libghostty-vt.so.0" "$dest/lib/libghostty-vt.so.0"
ln -s libghostty-vt.so.0 "$dest/lib/libghostty-vt.so"
cp -r -- "$out/include/ghostty" "$dest/include/"
sha256sum "$dest/lib/libghostty-vt.so.0"
