#!/usr/bin/env bash
# Workspace: instalar o borrar una skill relee el lanzamiento abierto, sin tocar nada.
# Uso: livetest.sh R binario [capturas]
set -euo pipefail
R=$1 B=$2 shots=${3:-}
source "$(dirname -- "${BASH_SOURCE[0]}")/common.sh"
skill() {
    mkdir -p "$HOME/.claude/skills/$1"
    printf -- '---\nname: %s\ndescription: skill inventada\n---\n' "$1" >"$HOME/.claude/skills/$1/SKILL.md"
}
go() { timeout 3 xdotool mousemove --window "$W" "$1" "$2" click 1; sleep 2; }
reads() { grep -c 'editor:disk:arsenal' "$fixture/app.log" || true; }
shot() { [[ -z $shots ]] || import -window root "$shots/$1.png"; }
skill una
skill otra
mkdir -p "$XDG_CONFIG_HOME/wyss-console/launch"
printf 'name = "Prueba"\ndirectory = "~"\n\n[session]\nagent = "claude_code"\npermission = "bypass"\n' \
    >"$XDG_CONFIG_HOME/wyss-console/launch/prueba.toml"
start_host
WYSS_WS_TIMING=1 run_window app.log "$B"
sleep 2
timeout 3 xdotool windowsize "$W" 1200 800
sleep 1
go 24 120
go 84 82                          # abre la lista de lanzamientos
go 160 285                        # Prueba
go 700 400                        # fuera de la lista: se pliega
go 287 151                        # pestaña Skills
shot antes
before=$(reads)
rm -rf "$HOME/.claude/skills/otra"
sleep 4
shot despues
[[ $(reads) -gt $before ]] || fail "borrar una skill no releyó: $before -> $(reads)"
echo PASS
