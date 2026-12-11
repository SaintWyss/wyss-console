#!/usr/bin/env bash
set -eu
R=$1 B=$2 S=$(realpath -- "$3")
source "$(dirname "$0")/common.sh"
mkdir -p "$S"
WYSS_CONSOLE_CMD="sh -i" run_window resize.log "$B" 1
geom() { timeout 2 xdotool getwindowgeometry "$W" | awk '/Geometry/ {print $2}'; }
sleep 1; timeout 3 xdotool windowfocus --sync "$W"
timeout 3 xdotool windowsize --sync "$W" 520 300; sleep 1.2
[[ $(geom) == 520x300 ]] || fail "achicar: la ventana quedó en $(geom)"
read -r rs cs <<<"$(size_to small)"
timeout 5 import -window root "$S/ui-4-resize.png"
timeout 3 xdotool windowsize --sync "$W" 1100 700; sleep 1.2
[[ $(geom) == 1100x700 ]] || fail "agrandar: la ventana quedó en $(geom)"
read -r rb cb <<<"$(size_to big)"
timeout 5 import -window root "$S/ui-5-resize.png"
echo "terminal: ${rs}x${cs} chica, ${rb}x${cb} grande"
(( cs >= 20 && rs >= 3 )) || fail "terminal chica demasiado chica: ${rs}x${cs}"
(( cb > cs && rb > rs )) || fail "la terminal no creció con la ventana: ${rs}x${cs} -> ${rb}x${cb}"
echo "OK resize"
