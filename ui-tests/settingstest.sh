#!/usr/bin/env bash
# Ajustes en una sola página: la lista lleva a cada sección y la marca sigue a la rueda.
# Uso: settingstest.sh R binario capturas. Coordenadas de una ventana de 1200x800.
set -euo pipefail
R=$1 B=$2 S=$(realpath -m -- "$3")
source "$(dirname -- "${BASH_SOURCE[0]}")/common.sh"
mkdir -p "$S"
[[ -z ${WYSS_TEST_GTK:-} ]] || cp -r -- "$WYSS_TEST_GTK" "$XDG_CONFIG_HOME/gtk-4.0"
click() { timeout 3 xdotool mousemove --window "$W" "$1" "$2" click 1; sleep 0.8; }
shot() { timeout 5 import -window root "$S/$1.png"; }
start_host
run_window app.log "$B"
sleep 2
timeout 3 xdotool windowsize "$W" 1200 800
sleep 1
click 25 775; sleep 2
shot settings-1-abre
# Alto de cada botón de la lista (1 a 9), en tres grupos.
ys=(0 94 136 178 220 280 322 364 406 466)
# El botón marcado es el único con el fondo claro.
marked() {
    local i best=0 most=0 light
    timeout 5 import -window root "$fixture/lista.png"
    for i in 1 2 3 4 5 6 7 8 9; do
        light=$(magick "$fixture/lista.png" -crop "4x4+255+${ys[i]}" +repage -colorspace Gray -format '%[fx:int(255*mean)]' info:)
        ((light <= most)) || { most=$light best=$i; }
    done
    echo "$best"
}
expect() { local got; got=$(marked); [[ $got == "$1" ]] || { shot settings-falla; fail "$2: marcada $got, esperaba $1 (ver $S/settings-falla.png)"; }; }
section() { click 120 "${ys[$1]}"; }
expect 1 "al abrir"
for n in 9 5 3 8 4; do section "$n"; expect "$n" "al elegir"; done
section 1
timeout 3 xdotool mousemove --window "$W" 420 400
seen=1                            # una sección baja puede pasar entera en un paso de rueda
for ((i = 0; i < 45; i++)); do
    timeout 3 xdotool click 5; sleep 0.3
    now=$(marked)
    ((now >= seen && now <= seen + 2)) || { shot settings-falla; fail "la rueda saltó de $seen a $now"; }
    seen=$now
    [[ $seen != 9 ]] || break
done
[[ $seen == 9 ]] || { shot settings-falla; fail "la rueda no llegó a la última: $seen"; }
shot settings-2-final
section 3
before=$(marked)
click 1126 353; sleep 1           # Terminal: cursor titilante
shot settings-3-cambio
grep -q '"cursor_blink": *true' "$XDG_CONFIG_HOME/wyss-console/preferences.json" || fail "el cambio no se guardó (ver $S/settings-3-cambio.png)"
expect "$before" "después de cambiar una opción"
click 25 24; click 25 775; sleep 1
expect 1 "al volver a Ajustes"
echo PASS
