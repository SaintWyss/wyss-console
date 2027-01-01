#!/usr/bin/env bash
# Builds Wyss Console for Windows from Linux and leaves the folder that runs there in "$1".
# The environment (linker, GTK of MSYS2 clang64, ghostty-vt.dll) comes from tools/windows/env.sh; see docs/WINDOWS.md.
set -euo pipefail
export LC_ALL=C
out=${1:?usage: package.sh <new folder>}
: "${WYSS_WIN_RC:?command that compiles resources, such as zig rc}"
: "${WYSS_WIN_SYSROOT:?folder of MSYS2 that holds clang64}" "${WYSS_WIN_GHOSTTY:?ghostty-vt.dll}"
: "${WYSS_GHOSTTY_LICENSE:?LICENSE of the checkout of Ghostty}"
target=x86_64-pc-windows-gnullvm
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.."
# Icon, version and manifest of the window.
version=$(sed -nE '0,/^version = "(.*)"/s//\1/p' Cargo.toml)
work=$(mktemp -d); trap 'rm -r -- "$work"' EXIT
cp -- tools/windows/wyss-console.{ico,manifest} "$work/"
sed -e "s/WYSS_NUMBERS/${version//./,},0/" -e "s/WYSS_TEXT/\"$version\"/" tools/windows/wyss-console.rc > "$work/app.rc"
(cd -- "$work" && $WYSS_WIN_RC app.rc app.res)
export WYSS_WIN_RESOURCES="$work/app.res"
# No path of the computer that builds.
flags="CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_RUSTFLAGS"
export "$flags=${!flags:-} --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=$PWD=/wyss"
app=${WYSS_APP:-mobile/build/arm64-v8a} # Linked phones update themselves from the computer: see mobile/build.sh.
[[ -f $app/version && -f $app/wyss-console.apk ]] || { echo "package.sh: run mobile/build.sh first" >&2; exit 1; }
cargo build --release --offline --locked --bins --target "$target"
cargo build --release --offline --locked --manifest-path remote/Cargo.toml --target-dir "${CARGO_TARGET_DIR:-target}" --target "$target"
[[ ! -e $out ]] || { echo "package.sh: $out already exists" >&2; exit 1; }
mkdir -p -- "$out/bin" "$out/share/glib-2.0" "$out/app"
cp -- "$app/wyss-console.apk" "$app/version" "$out/app/"
cp -- "${CARGO_TARGET_DIR:-target}/$target/release/"wyss-{console,host,screen,remote}.exe "$WYSS_WIN_GHOSTTY" "$out/bin/"
# The panel command: the same program under the name agents type (see src/bin/wyss-host.rs).
cp -- "$out/bin/wyss-host.exe" "$out/bin/wyss-panel.exe"
# Every library they need, and what those need, unless Windows has it.
python3 -I - "$out/bin" "$WYSS_WIN_SYSROOT/clang64/bin" <<'PY'
import pathlib, re, shutil, subprocess, sys
out, source = map(pathlib.Path, sys.argv[1:])
todo = list(out.iterdir())
have = {p.name.lower() for p in todo}
ours = {p.name.lower(): p for p in source.glob("*.dll")}
while todo:
    text = subprocess.run(["objdump", "-p", todo.pop()], capture_output=True, text=True, check=True).stdout
    for name in {n.lower() for n in re.findall(r"DLL Name: (\S+)", text)} - have:
        have.add(name)
        if name in ours:
            todo.append(pathlib.Path(shutil.copy(ours[name], out)))
PY
cp -r -- "$WYSS_WIN_SYSROOT/clang64/share/glib-2.0/schemas" "$out/share/glib-2.0/"
glib-compile-schemas "$out/share/glib-2.0/schemas"
# The helper that parses what programs print must reach no window call.
if objdump -p "$out/bin/wyss-screen.exe" | grep -qiE 'DLL Name: (user32|gdi32)'; then
    echo "package.sh: wyss-screen.exe imports the window library" >&2; exit 1
fi
# What the licences of everything inside ask to hand over with it.
mkdir -- "$out/licenses"
cp -- LICENSE THIRD-PARTY.md "$out/licenses/"
cp -- "$WYSS_GHOSTTY_LICENSE" "$out/licenses/ghostty.txt"
cp -r -- "$WYSS_WIN_SYSROOT/clang64/share/licenses" "$out/licenses/libraries"
for manifest in Cargo.toml remote/Cargo.toml; do
    cargo metadata --offline --locked --format-version 1 --filter-platform "$target" --manifest-path "$manifest" |
        python3 -I tools/crate-licenses.py "$out/licenses/rust"
done
# The installer, with the folder inside.
tar --sort=name --owner=0 --group=0 --mtime=@0 -C "$out" -cf - bin share app licenses | gzip -9n > "$work/payload.tar.gz"
print=$(sha256sum "$work/payload.tar.gz")
WYSS_PAYLOAD="$work/payload.tar.gz" WYSS_VERSION="$version" WYSS_BUILD="$version-${print:0:8}" \
    cargo build --release --offline --locked --target "$target" --manifest-path tools/windows/setup/Cargo.toml
cp -- "${CARGO_TARGET_DIR:-tools/windows/setup/target}/$target/release/wyss-setup.exe" "$out/WyssConsole-$version-setup.exe"
