#!/usr/bin/env bash
set -euo pipefail

repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
prefix="$HOME/.local/opt/wyss-console-native"
previous="$prefix.previous"
apps="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
desktop="$apps/wyss-console-native.desktop"
bindir="$HOME/.local/bin"
link="$bindir/wyss-console-native"
panel="$bindir/wyss-panel"
build="${CARGO_TARGET_DIR:-$repo/target}/release"
bins=(wyss-console wyss-host wyss-screen wyss-remote)
remote="${CARGO_TARGET_DIR:-$repo/remote/target}/release/wyss-remote"
app="$repo/mobile/build/arm64-v8a"
ghostty="$repo/third_party/ghostty/lib/libghostty-vt.so.0"
# The package of tools/package-linux.sh carries everything built beside this script.
if [[ -f "$repo/.wyss-package" ]]; then
    build="$repo/bin"; remote="$repo/bin/wyss-remote"
    ghostty="$repo/lib/libghostty-vt.so.0"; app="$repo/app"
fi

die() { printf 'install.sh: %s\n' "$*" >&2; exit 1; }
owned() { [[ ! -L "$1" && -f "$1/.wyss-native-install" ]]; }
check_slot() {
    if [[ -e "$1" || -L "$1" ]]; then
        owned "$1" || die "ruta ocupada por otra instalación: $1"
    fi
}

case "${1:-status}" in
    install)
        check_slot "$prefix"
        check_slot "$previous"
        [[ ! -e "$desktop" ]] || grep -qx 'X-Wyss-Native=true' "$desktop" ||
            die "entrada de escritorio ocupada: $desktop"
        if [[ -e "$link" || -L "$link" ]]; then
            [[ $(readlink "$link") == "$prefix/bin/wyss-console" ]] ||
                die "lanzador ocupado: $link"
        fi
        if [[ -e "$panel" || -L "$panel" ]]; then
            [[ $(readlink "$panel") == "$prefix/bin/wyss-panel" ]] ||
                die "lanzador ocupado: $panel"
        fi
        for bin in "${bins[@]}"; do
            [[ $bin != wyss-remote ]] || continue
            [[ -x "$build/$bin" ]] || die "falta $build/$bin"
        done
        [[ -x "$remote" ]] || die "falta $remote: compilá también remote/"
        [[ -f "$ghostty" ]] || die "falta $ghostty"

        mkdir -p -- "$(dirname -- "$prefix")" "$apps" "$bindir"
        stage=$(mktemp -d "$prefix.new.XXXXXX")
        trap 'rm -rf -- "$stage"' EXIT
        mkdir -- "$stage/bin" "$stage/lib"
        install -m 755 -- "$ghostty" "$stage/lib/libghostty-vt.so.0"
        for bin in "${bins[@]}"; do
            source="$build/$bin"
            [[ $bin != wyss-remote ]] || source="$remote"
            install -m 755 -- "$source" "$stage/bin/$bin"
        done
        # Linked phones update themselves from here.
        if [[ -f "$app/wyss-console.apk" && -f "$app/version" ]]; then
            mkdir -- "$stage/app"
            install -m 644 -- "$app/wyss-console.apk" "$app/version" "$stage/app/"
        else
            printf 'Sin la app para celulares: falta armarla con mobile/build.sh\n' >&2
        fi
        libraries=$(ldd "$stage/bin/wyss-console")
        if grep -q 'not found' <<< "$libraries"; then
            die "faltan bibliotecas de ejecución. Instalá GTK4 compatible"
        fi
        loaded=$(awk '$1 == "libghostty-vt.so.0" { sub(/^[^>]*=> /, ""); sub(/ \(0x[0-9a-f]+\)$/, ""); print }' <<< "$libraries")
        [[ -n "$loaded" && "$loaded" -ef "$stage/lib/libghostty-vt.so.0" ]] ||
            die "wyss-console no usa la libghostty-vt empaquetada"
        cat > "$stage/bin/wyss-panel" <<'PANEL'
#!/bin/bash
set -euo pipefail
script=$(readlink -f -- "${BASH_SOURCE[0]}")
exec "${script%/*}/wyss-console" panel "$@"
PANEL
        chmod 755 -- "$stage/bin/wyss-panel"
        (cd -- "$stage/bin" && sha256sum "${bins[@]}" wyss-panel ../lib/libghostty-vt.so.0
            [[ ! -d ../app ]] || sha256sum ../app/*) > "$stage/SHA256"
        touch -- "$stage/.wyss-native-install"
        if owned "$prefix"; then
            if owned "$previous"; then rm -rf -- "$previous"; fi
            mv -- "$prefix" "$previous"
        fi
        if ! mv -- "$stage" "$prefix"; then
            if owned "$previous"; then mv -- "$previous" "$prefix"; fi
            die "no se pudo activar la instalación"
        fi

        # Desktop Entry Exec escaping plus escaping literal field codes.
        exec_path="$prefix/bin/wyss-console"
        exec_path=${exec_path//\\/\\\\}
        exec_path=${exec_path//\"/\\\"}
        exec_path=${exec_path//\$/\\\$}
        exec_path=${exec_path//\`/\\\`}
        exec_path=${exec_path//%/%%}
        exec_path=${exec_path//\\/\\\\}
        cat > "$desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Wyss Console
GenericName=Terminal
Comment=Terminal y espacio de trabajo GTK4
Exec="$exec_path"
Icon=utilities-terminal
Terminal=false
Categories=System;TerminalEmulator;
Keywords=wyss;consola;console;terminal;nativa;native;
StartupWMClass=dev.wyss.Console
X-Wyss-Native=true
DESKTOP
        ln -sfn -- "$prefix/bin/wyss-console" "$link"
        ln -sfn -- "$prefix/bin/wyss-panel" "$panel"
        printf 'Instalado en %s\n' "$prefix"
        ;;
    rollback)
        check_slot "$prefix"
        check_slot "$previous"
        owned "$prefix" && owned "$previous" || die "se necesitan dos instalaciones"
        stage=$(mktemp -d "$prefix.rollback.XXXXXX")
        mv -- "$prefix" "$stage/current"
        if ! mv -- "$previous" "$prefix"; then
            mv -- "$stage/current" "$prefix"
            rmdir -- "$stage"
            die "no se pudo restaurar la versión anterior"
        fi
        mv -- "$stage/current" "$previous"
        rmdir -- "$stage"
        if [[ -x "$prefix/bin/wyss-panel" ]]; then
            if [[ ! -e "$panel" && ! -L "$panel" ]]; then
                ln -s -- "$prefix/bin/wyss-panel" "$panel"
            fi
        elif [[ -L "$panel" && $(readlink "$panel") == "$prefix/bin/wyss-panel" ]]; then
            rm -- "$panel"
        fi
        printf 'Versión anterior restaurada en %s\n' "$prefix"
        ;;
    uninstall)
        check_slot "$prefix"
        check_slot "$previous"
        if [[ -f "$desktop" ]] && grep -qx 'X-Wyss-Native=true' "$desktop"; then
            rm -- "$desktop"
        fi
        if [[ -L "$link" && $(readlink "$link") == "$prefix/bin/wyss-console" ]]; then
            rm -- "$link"
        fi
        if [[ -L "$panel" && $(readlink "$panel") == "$prefix/bin/wyss-panel" ]]; then
            rm -- "$panel"
        fi
        for slot in "$prefix" "$previous"; do
            if owned "$slot"; then rm -rf -- "$slot"; fi
        done
        printf 'Instalación de Wyss Console eliminada\n'
        ;;
    status)
        if owned "$prefix"; then
            printf 'Instalado en %s\n' "$prefix"
            (cd -- "$prefix/bin" && sha256sum --check ../SHA256)
            if owned "$previous"; then printf 'Hay una versión anterior en %s\n' "$previous"; fi
        else
            printf 'Sin instalación administrada en %s\n' "$prefix"
        fi
        ;;
    *) die "uso: $0 install|rollback|uninstall|status" ;;
esac
