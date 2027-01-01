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
arsenal() { go 24 152; }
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
# Último uso y mover de grupo: «Unsorted», la primera skill y su lista de grupos.
S=$(realpath -m -- "${3:-$fixture/capturas}"); mkdir -p "$S"
printf '{"skillUsage":{"una":{"usageCount":1,"lastUsedAt":%s000}}}' "$(date -d '3 days ago' +%s)" >"$HOME/.claude.json"
terminal; arsenal
go 150 178
timeout 5 import -window root "$S/arsenal-lista.png"
go 150 262                        # «una», la segunda fila
timeout 5 import -window root "$S/arsenal-ficha.png"
order="$XDG_DATA_HOME/wyss-console/arsenal/arsenal-order.json"
[[ ! -e $order ]] || fail "control: ya había un orden guardado"
go 900 600                        # fuera de la lista lateral: se pliega
go 200 186                        # la lista de grupos
timeout 5 import -window root "$S/arsenal-grupos.png"
timeout 3 xdotool key Down; timeout 3 xdotool key Return; sleep 3
timeout 5 import -window root "$S/arsenal-movida.png"
grep -q '"skill/una":{"theme":"ideas"' "$order" || fail "la skill no cambió de grupo (ver $S/arsenal-grupos.png)"
# Por uso: sacar «una» y deshacer. Lo que se saca queda entero en la carpeta de la app.
go 269 77
go 87 167                         # la casilla de «una»
timeout 5 import -window root "$S/arsenal-uso.png"
go 684 217                        # «Take out 1»
timeout 5 import -window root "$S/arsenal-uso-sacada.png"
kept="$XDG_DATA_HOME/wyss-console/arsenal/removed-skills"
[[ ! -e $HOME/.claude/skills/una && -d $HOME/.claude/skills/dos ]] || fail "«una» no se sacó (ver $S/arsenal-uso.png)"
[[ $(find "$kept" -name SKILL.md | wc -l) == 1 ]] || fail "la skill sacada no quedó guardada"
terminal; skill tres; arsenal     # un cambio en disco redibuja todo y no pierde el deshacer
go 269 77
timeout 5 import -window root "$S/arsenal-uso-vuelta.png"
go 816 150                        # «Undo»
[[ -f $HOME/.claude/skills/una/SKILL.md ]] || fail "deshacer no la devolvió (ver $S/arsenal-uso-sacada.png)"
echo PASS
