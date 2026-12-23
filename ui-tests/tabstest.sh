#!/usr/bin/env bash
# Con más pestañas de las que entran, la recién abierta queda a la vista (su raya clara de activa).
set -eu
R=$1 B=$2 S=$(realpath -m -- "$3")
source "$(dirname "$0")/common.sh"
mkdir -p "$S"
start_host
run_window tabs.log "$B"; sleep 2
timeout 3 xdotool windowsize "$W" 1200 800; sleep 1
timeout 3 xdotool windowfocus "$W" 2>/dev/null || true
for i in $(seq 2 14); do
    timeout 3 xdotool key ctrl+shift+t; sleep 0.8
    timeout 5 import -window root -crop 1000x60+50+0 +repage "$S/tabs-$i.png"
    # La raya de la pestaña activa: una fila con muchos píxeles casi blancos seguidos.
    line=$(magick "$S/tabs-$i.png" -colorspace gray -threshold 80% -scale 1x60! -format '%[fx:maxima>0.06?1:0]' info:)
    [[ $line == 1 ]] || fail "la pestaña $i se abrió fuera de la vista (ver $S/tabs-$i.png)"
done
# Al aparecer la memoria la pestaña se ensancha: la última tiene que seguir entera, con su ×
# (raya de 169 px; cortada por el botón » mide unos 120).
sleep 4
timeout 5 import -window root -crop 1000x60+50+0 +repage "$S/tabs-final.png"
width=$(magick "$S/tabs-final.png" -colorspace gray -threshold 80% -scale 1x60! -format '%[fx:round(maxima*1000)]' info:)
[[ $width -ge 150 ]] || fail "la última pestaña quedó cortada ($width px, ver $S/tabs-final.png)"
[[ $(terminals | wc -l) == 14 ]] || fail "se esperaban 14 terminales"
echo "OK pestañas: la recién abierta queda siempre a la vista"
