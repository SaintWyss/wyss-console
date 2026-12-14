#!/usr/bin/env bash
# Arsenal: volver a la pestaña no la redibuja; una skill nueva en disco sí.
# Uso: arsenaltest.sh R binario
set -euo pipefail
R=$1 B=$2
source "$(dirname -- "${BASH_SOURCE[0]}")/common.sh"
skill() {
    mkdir -p "$HOME/.claude/skills/$1"
    printf -- '---\nname: %s\ndescription: skill inventada\n---\n' "$1" >"$HOME/.claude/skills/$1/SKILL.md"
}
go() { timeout 3 xdotool mousemove --window "$W" "$1" "$2" click 1; sleep 3; }
loads() { grep -c '^ars:load' "$fixture/app.log" || true; }
draws() { grep -c '^ars:draw' "$fixture/app.log" || true; }
terminal() { go 24 24; }
arsenal() { go 24 88; }
skill una
start_host
WYSS_WS_TIMING=1 run_window app.log "$B"
sleep 2
timeout 3 xdotool windowsize "$W" 1200 800
sleep 1
arsenal
[[ $(loads) == 1 && $(draws) == 1 ]] || fail "primera apertura: loads=$(loads) draws=$(draws)"
terminal; arsenal
[[ $(loads) == 2 && $(draws) == 1 ]] || fail "sin cambios no se redibuja: loads=$(loads) draws=$(draws)"
terminal; skill dos; arsenal
[[ $(loads) == 3 && $(draws) == 2 ]] || fail "una skill nueva se ve: loads=$(loads) draws=$(draws)"
echo PASS
