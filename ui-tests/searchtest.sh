#!/usr/bin/env bash
# Ctrl+Shift+F busca en el historial: contador «1 of 1» para una palabra que está y «No matches» para una que no.
set -eu
R=$1 B=$2 S=$(realpath -- "$3")
source "$(dirname "$0")/common.sh"
mkdir -p "$S"
# Captura y mide cuánto texto hay en la franja x..x+w de la barra de búsqueda (fondo liso: 0 si está vacía).
shot() { timeout 5 import -window root "$1"; }
ink() { magick "$1" -crop "${3}x20+$2+60" +repage -colorspace Gray -format '%[fx:int(standard_deviation*1000)]' info:; }
type_query() { timeout 3 xdotool key ctrl+a; timeout 10 xdotool type --delay 60 "$1"; timeout 3 xdotool key Return; sleep 1; }
WYSS_CONSOLE_CMD='seq 1 20; echo ZEBRAFINCH; seq 21 150; sleep 120' run_window search.log "$B" 1
timeout 3 xdotool windowsize "$W" 1200 800; sleep 1.5; timeout 3 xdotool windowfocus "$W" 2>/dev/null || true
timeout 3 xdotool key ctrl+shift+f; sleep 0.5
type_query NOPEXYZ
shot "$S/search-1-sin.png"
# «No matches» llega hasta x≈402; «1 of 1» termina en x≈383.
(( $(ink "$S/search-1-sin.png" 390 20) > 20 )) || fail "control: sin coincidencias debía leerse «No matches» y la franja está vacía"
type_query ZEBRAFINCH
shot "$S/search-2-con.png"
(( $(ink "$S/search-2-con.png" 350 35) > 20 )) || fail "buscar ZEBRAFINCH no mostró el contador (ver $S/search-2-con.png)"
(( $(ink "$S/search-2-con.png" 390 20) < 5 )) || fail "buscar ZEBRAFINCH muestra «No matches» (ver $S/search-2-con.png)"
echo "OK búsqueda: «1 of 1» con la palabra presente, «No matches» sin ella"
