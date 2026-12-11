#!/usr/bin/env bash
set -eu
R=$1 B=$2 S=$(realpath -- "$3")
source "$(dirname "$0")/common.sh"
mkdir -p "$S"
start_host
count() { request term_list; }
expect_count() { # etiqueta esperado
    local got; got=$(count)
    [[ "$got" == "$2" ]] || fail "$1: el host tiene $got terminales y se esperaban $2"
    echo "OK   $1: $got"
}
shot(){ sleep 0.8; timeout 5 import -window root "$S/split-$1.png"; }
k(){ timeout 10 xdotool type --delay 50 "$1"; timeout 3 xdotool key Return; sleep 0.7; }
run_window split.log "$B"; sleep 2.5
timeout 3 xdotool windowsize $W 1200 800; timeout 3 xdotool windowfocus $W 2>/dev/null; sleep 0.8
timeout 3 xdotool mousemove --window $W 600 400 click 1; sleep 0.3
k "echo uno"; expect_count inicio 1
timeout 3 xdotool key ctrl+shift+d; sleep 1.5; expect_count "Ctrl+Shift+D" 2
k "echo panel derecho"
timeout 3 xdotool key ctrl+shift+Left; sleep 0.4; k "echo panel izquierdo"; shot 1-split
timeout 3 xdotool key ctrl+shift+e; sleep 1.5; expect_count "Ctrl+Shift+E" 3; k "echo abajo"; shot 2-tres
timeout 3 xdotool key ctrl+shift+w; sleep 1.5; expect_count "Ctrl+Shift+W" 2; shot 3-cerrado
k "cd /"; sleep 3; shot 4-cd
read -r _ c0 <<<"$(size_to antes)"
X=$(python3 -c 'print(52+ (1200-52)//2)'); timeout 3 xdotool mousemove --window $W $X 400 mousedown 1 mousemove --window $W $((X-150)) 400 mousemove --window $W $((X-250)) 400 mouseup 1; sleep 1; read -r _ c1 <<<"$(size_to despues)"; shot 5-arrastre
(( c1 != c0 )) || fail "el arrastre del divisor no cambió el ancho del panel ($c0 columnas antes y después)"
echo "OK   arrastre: $c0 -> $c1 columnas"
timeout 3 xdotool key ctrl+shift+t; sleep 1.5; expect_count "Ctrl+Shift+T" 3; k "echo pestaña dos"
timeout 3 xdotool key ctrl+shift+Prior; sleep 0.8; shot 6-pgup
expect_count "Ctrl+Shift+PgUp" 3
echo "OK split"
