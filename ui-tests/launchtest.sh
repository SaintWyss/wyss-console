#!/usr/bin/env bash
# Workspace: Save escribe el lanzamiento en disco y Delete launch (con su confirmación) lo borra.
# Coordenadas de una ventana de 1200x800; si cambia el diseño del editor, ajustarlas.
set -eu
R=$1 B=$2 S=$(realpath -- "$3")
source "$(dirname "$0")/common.sh"
mkdir -p "$S"
f="$XDG_CONFIG_HOME/wyss-console/launch/actualizar-sistema.toml"
start_host
run_window launch.log "$B"; sleep 2.5
timeout 3 xdotool windowsize "$W" 1200 800; sleep 1; timeout 3 xdotool windowfocus "$W" 2>/dev/null || true
click() { timeout 3 xdotool mousemove --window "$W" "$1" "$2" click 1; sleep 1.5; }
click 25 56                       # Workspace: abre «Actualizar sistema»
[[ -f $f ]] || fail "control: el lanzamiento de ejemplo no está en disco antes de empezar"
before=$(stat -c %Y -- "$f"); sleep 1.1
click 1090 760                    # Save
[[ -f $f && $(stat -c %Y -- "$f") -gt $before ]] || fail "Save no reescribió $f"
click 210 760                     # Delete launch
timeout 5 import -window root "$S/launch-confirm.png"
[[ -f $f ]] || fail "Delete borró sin pedir confirmación"
click 135 51                      # Delete del popover de confirmación
[[ ! -e $f ]] || fail "confirmar Delete no borró $f (ver $S/launch-confirm.png)"
echo "OK lanzamiento: Save reescribe, Delete pide confirmación y borra"
