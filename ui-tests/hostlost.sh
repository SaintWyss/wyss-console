#!/usr/bin/env bash
# Con el host muerto la ventana avisa en vez de quedar congelada sin decir nada.
set -eu
R=$1 B=$2 S=$(realpath -- "$3")
source "$(dirname "$0")/common.sh"
mkdir -p "$S"
diffpx() { local n; n=$(compare -metric AE "$1" "$2" null: 2>&1 || true); n=${n%% *}; echo "${n%%.*}"; }
start_host
run_window hostlost.log "$B"; sleep 2.5
timeout 3 xdotool windowsize "$W" 1200 800; sleep 1
timeout 5 import -window root "$S/hl-1-vivo.png"
timeout 5 import -window root "$S/hl-1b-vivo.png"
ruido=$(diffpx "$S/hl-1-vivo.png" "$S/hl-1b-vivo.png")
(( ruido < 500 )) || fail "control: dos capturas sin cambios difieren en $ruido píxeles"
kill -KILL "$host_pid"; wait "$host_pid" 2>/dev/null || true; host_pid=
sleep 1.5
timeout 5 import -window root "$S/hl-2-recien-caido.png"
sleep 6
timeout 5 import -window root "$S/hl-3-aviso.png"
n=$(diffpx "$S/hl-1b-vivo.png" "$S/hl-3-aviso.png")
(( n > 1000 )) || fail "el host murió y la ventana no avisó ($n píxeles de diferencia)"
echo "OK aviso de host caído ($n píxeles; ruido $ruido)"
