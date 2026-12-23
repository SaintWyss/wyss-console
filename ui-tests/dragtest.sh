#!/usr/bin/env bash
# Arrastrar una pestaña la cambia de lugar, sigue activa y el orden queda al reabrir.
set -eu
R=$1 B=$2 S=$(realpath -m -- "$3")
source "$(dirname "$0")/common.sh"
mkdir -p "$S"
layout() { python3 -I -c 'import json,sys; d=json.load(open(sys.argv[1])); print(*[t["n"] for t in d["tabs"]], "activa", d["tabs"][d["active"]]["n"])' "$(grep -rl '"tabs"' "$XDG_STATE_HOME" "$XDG_CONFIG_HOME" | head -1)"; }
drag() {
    local x
    timeout 3 xdotool mousemove --window "$W" "$1" 24 mousedown 1; sleep 0.3
    for x in $(seq "$1" "$(($1 < $2 ? 15 : -15))" "$2") "$2"; do timeout 3 xdotool mousemove --window "$W" "$x" 24; sleep 0.04; done
    timeout 5 import -window root "$S/drag-$3.png"
    timeout 3 xdotool mouseup 1; sleep 1
}
start_host
run_window drag.log "$B"; sleep 2
timeout 3 xdotool windowsize "$W" 1200 800; sleep 1
timeout 3 xdotool windowfocus "$W" 2>/dev/null || true
for _ in 2 3; do timeout 3 xdotool key ctrl+shift+t; sleep 1; done
sleep 3
[[ $(layout) == "1 2 3 activa 3" ]] || fail "control: orden inicial $(layout)"
drag 90 480 derecha
[[ $(layout) == "2 3 1 activa 1" ]] || fail "llevar la primera al final: $(layout) (ver $S/drag-derecha.png)"
drag 420 70 izquierda
[[ $(layout) == "1 2 3 activa 1" ]] || fail "traer la última al principio: $(layout) (ver $S/drag-izquierda.png)"
drag 90 93 nada
[[ $(layout) == "1 2 3 activa 1" ]] || fail "un clic con temblor movió la pestaña: $(layout)"
drag 90 330 medio
want=$(layout)
[[ $want == "2 1 3 activa 1" ]] || fail "llevar la primera al medio: $want (ver $S/drag-medio.png)"
stop_window; run_window drag2.log "$B"; sleep 2.5
timeout 5 import -window root "$S/drag-reabierta.png"
[[ $(layout) == "$want" ]] || fail "al reabrir cambió el orden: $(layout)"
# Con más pestañas de las que entran, llevarla contra el borde izquierdo corre la barra hasta el principio.
for _ in $(seq 4 12); do timeout 3 xdotool key ctrl+shift+t; sleep 0.8; done
sleep 3
timeout 3 xdotool mousemove --window "$W" 850 24 mousedown 1; sleep 0.3
for x in $(seq 840 -20 60) $(for _ in {1..30}; do echo 57 58; done); do timeout 3 xdotool mousemove --window "$W" "$x" 24; sleep 0.04; done
timeout 5 import -window root "$S/drag-borde.png"
timeout 3 xdotool mouseup 1; sleep 1
read -r first _ <<<"$(layout)"
[[ $first == "$(layout | sed 's/.* //')" && $first != 2 ]] || fail "contra el borde no llegó al principio: $(layout) (ver $S/drag-borde.png)"
echo "OK arrastrar pestañas"
