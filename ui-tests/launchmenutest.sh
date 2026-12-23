#!/usr/bin/env bash
# Menú Launch con más lanzamientos de los que entran: la rueda llega al último y se puede abrir.
set -eu
R=$1 B=$2 S=$(realpath -m -- "$3")
source "$(dirname "$0")/common.sh"
mkdir -p "$S" "$XDG_CONFIG_HOME/wyss-console/launch"
for i in $(seq 10 39); do
    printf 'name = "Prueba %s"\ndirectory = "~"\ncommands = ["touch %s/abierto-%s"]\n' "$i" "$fixture" "$i" \
        >"$XDG_CONFIG_HOME/wyss-console/launch/prueba-$i.toml"
done
start_host
WYSS_CONSOLE_DEMO=launch-menu run_window launchmenu.log "$B"; sleep 2.5
timeout 3 xdotool windowsize "$W" 1200 500; sleep 1
timeout 3 xdotool windowfocus "$W" 2>/dev/null || true
timeout 3 xdotool mousemove --window "$W" 950 300
timeout 10 xdotool click --repeat 40 --delay 20 5; sleep 1
timeout 5 import -window root "$S/launchmenu-abajo.png"
timeout 3 xdotool mousemove --window "$W" 950 428 click 1; sleep 1.5   # última fila, sobre el pie
timeout 5 import -window root "$S/launchmenu-permiso.png"
timeout 3 xdotool key Tab; timeout 3 xdotool key Return                # Approve and run
for ((i = 0; i < 50; i++)); do [[ -e "$fixture/abierto-39" ]] && break; sleep 0.1; done
[[ -e "$fixture/abierto-39" ]] || fail "no se pudo abrir el último lanzamiento (ver $S/launchmenu-abajo.png)"
# El buscador: con el menú recién abierto se escribe y Enter abre el primero que queda.
timeout 3 xdotool mousemove --window "$W" 1066 24 click 1; sleep 1
open=$(terminals | wc -l)
timeout 3 xdotool key Return; sleep 1
[[ $(terminals | wc -l) == "$open" ]] || fail "Enter sin escribir nada abrió un lanzamiento"
timeout 5 import -window root "$S/launchmenu-vacio.png"
timeout 5 xdotool type --delay 40 "a 27"; sleep 0.5
timeout 5 import -window root "$S/launchmenu-buscar.png"
timeout 3 xdotool key Return; sleep 1.5
timeout 3 xdotool key Tab; timeout 3 xdotool key Return                # Approve and run
for ((i = 0; i < 50; i++)); do [[ -e "$fixture/abierto-27" ]] && break; sleep 0.1; done
[[ -e "$fixture/abierto-27" ]] || fail "el buscador no abrió el lanzamiento (ver $S/launchmenu-buscar.png)"
echo "OK menú Launch: la rueda llega al último lanzamiento y abre, y el buscador también"
