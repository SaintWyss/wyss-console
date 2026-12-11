#!/usr/bin/env bash
set -eu
R=$1 B=$2 S=$(realpath -- "$3")
source "$(dirname "$0")/common.sh"
mkdir -p "$S"
WYSS_CONSOLE_CMD='printf "hola mundo\r\nsegunda línea  \r\ntercera fila final\r\n"; sleep 60' run_window selection.log "$B" 1
timeout 3 xdotool windowsize $W 1200 800; sleep 1.5; timeout 3 xdotool windowfocus $W 2>/dev/null || true
# Celda (fila, columna) en píxeles de la ventana de 1200x800: la terminal arranca a la derecha
# de la barra lateral y debajo de las pestañas. Ajustar con X0, Y0, CW y CH si cambia el tema o la fuente.
X0=${X0:-65} Y0=${Y0:-64} CW=${CW:-9.6} CH=${CH:-22}
cell() { python3 -c "print(int($X0 + $2*$CW + $CW/2), int($Y0 + $1*$CH + $CH/2))"; }
bad=0
expect() { # etiqueta selección texto-esperado
    local got
    got=$(timeout 2 xclip -o -selection "$2" 2>/dev/null || true)
    if [[ "$got" == "$3" ]]; then echo "OK   $1"; else echo "FAIL $1: se esperaba $(printf %q "$3") y llegó $(printf %q "$got")"; bad=1; fi
}
# 1) arrastre de (0,5) a (1,6), con una línea de por medio
read x1 y1 <<<"$(cell 0 5)"; read x2 y2 <<<"$(cell 1 6)"
timeout 3 xdotool mousemove --window $W $x1 $y1 mousedown 1 mousemove --window $W $((x1+20)) $y1 mousemove --window $W $x2 $y2 mouseup 1; sleep 0.4
timeout 5 import -window root "$S/sel-1-arrastre.png"
expect "arrastre llena PRIMARY" primary $'mundo\nsegunda'
timeout 3 xdotool key ctrl+c; sleep 0.3
expect "Ctrl+C copia al portapapeles" clipboard $'mundo\nsegunda'
# 2) doble clic en 'segunda' selecciona la palabra
read x y <<<"$(cell 1 2)"; timeout 3 xdotool mousemove --window $W $x $y click --repeat 2 --delay 80 1; sleep 0.4
expect "doble clic toma la palabra" primary segunda
# 3) triple clic toma la fila sin los espacios finales
read x y <<<"$(cell 2 3)"; timeout 3 xdotool mousemove --window $W $x $y click --repeat 3 --delay 80 1; sleep 0.4
timeout 5 import -window root "$S/sel-2-triple.png"
expect "triple clic toma la fila" primary 'tercera fila final'
exit $bad
