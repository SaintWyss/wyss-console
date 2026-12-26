#!/usr/bin/env bash
# Builds Wyss Console for Windows from Linux and leaves the folder that runs there in "$1".
# The environment (linker, GTK of MSYS2 clang64, ghostty-vt.dll) comes from docs/WINDOWS.md.
set -euo pipefail
export LC_ALL=C
out=${1:?usage: package.sh <new folder>}
: "${WYSS_WIN_RC:?command that compiles resources, such as zig rc}"
: "${WYSS_WIN_SYSROOT:?folder of MSYS2 that holds clang64}" "${WYSS_WIN_GHOSTTY:?ghostty-vt.dll}"
target=x86_64-pc-windows-gnullvm
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.."
# Icon, version and manifest of the window.
version=$(sed -nE '0,/^version = "(.*)"/s//\1/p' Cargo.toml)
work=$(mktemp -d); trap 'rm -r -- "$work"' EXIT
cp -- tools/windows/wyss-console.{ico,manifest} "$work/"
sed -e "s/WYSS_NUMBERS/${version//./,},0/" -e "s/WYSS_TEXT/\"$version\"/" tools/windows/wyss-console.rc > "$work/app.rc"
(cd -- "$work" && $WYSS_WIN_RC app.rc app.res)
export WYSS_WIN_RESOURCES="$work/app.res"
cargo build --release --offline --locked --bins --target "$target"
[[ ! -e $out ]] || { echo "package.sh: $out already exists" >&2; exit 1; }
mkdir -p -- "$out/bin" "$out/share/glib-2.0"
cp -- "${CARGO_TARGET_DIR:-target}/$target/release/"wyss-{console,host,screen}.exe "$WYSS_WIN_GHOSTTY" "$out/bin/"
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
