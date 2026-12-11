#!/usr/bin/env bash
# Con el host muerto la ventana avisa en vez de quedar congelada sin decir nada.
set -eu
R=$1 B=$2 S=$(realpath -- "$3")
source "$(dirname "$0")/common.sh"
mkdir -p "$S"
# Franja del banner (y 47..73): rojo menos verde de su media, y texto entre x 450 y 690 (solo llega ahí la frase del host caído;
# la del límite de terminales termina en x≈400).
redness() { magick "$1" -crop 1100x26+60+47 +repage -format '%[fx:int((mean.r-mean.g)*1000)]' info:; }
text_far() { magick "$1" -crop 240x20+450+50 +repage -colorspace Gray -format '%[fx:int(standard_deviation*1000)]' info:; }
start_host
run_window hostlost.log "$B"; sleep 2.5
timeout 3 xdotool windowsize "$W" 1200 800; sleep 1
timeout 5 import -window root "$S/hl-1-vivo.png"
(( $(redness "$S/hl-1-vivo.png") < 20 )) || fail "control: la ventana viva ya muestra un banner rojo"
kill -KILL "$host_pid"; wait "$host_pid" 2>/dev/null || true; host_pid=
sleep 8
timeout 5 import -window root "$S/hl-3-aviso.png"
r=$(redness "$S/hl-3-aviso.png"); t=$(text_far "$S/hl-3-aviso.png")
(( r > 60 )) || fail "el host murió y no hay banner rojo (rojo $r; ver $S/hl-3-aviso.png)"
(( t > 20 )) || fail "hay un banner pero no es la frase del host caído (texto largo $t; ver $S/hl-3-aviso.png)"
echo "OK aviso de host caído (rojo $r, texto largo $t)"
