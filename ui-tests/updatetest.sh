#!/usr/bin/env bash
# Ajustes → Acerca de → Actualizaciones, con un wyss-remote de mentira: no usa la red ni instala nada.
# Uso: updatetest.sh R binario capturas. Coordenadas de una ventana de 1200x800.
set -euo pipefail
R=$1 B=$2 S=$(realpath -m -- "$3")
source "$(dirname -- "${BASH_SOURCE[0]}")/common.sh"
mkdir -p "$S" "$fixture/bin"
install -m 755 -- "$R"/bin/* "$fixture/bin/"
B="$fixture/bin/${B##*/}"
# Un binario: la ventana ejecuta el archivo que verificó, abierto, y así un script no arranca.
rm -- "$fixture/bin/wyss-remote"
cc -x c -o "$fixture/bin/wyss-remote" - <<'FAKE'
#include <stdio.h>
#include <string.h>
int main(int n, char **a) {
    if (n != 4 || strcmp(a[1], "update")) { puts("{\"err\":{\"code\":\"missing\"}}"); return 0; }
    FILE *calls = fopen("calls", "a"), *answer = fopen("answer", "r");
    fprintf(calls, "%s %s\n", a[2], a[3]);
    for (int c; (c = fgetc(answer)) != EOF;) putchar(c);
    return 0;
}
FAKE
chmod 755 -- "$fixture/bin/wyss-remote"
click() { timeout 3 xdotool mousemove --window "$W" "$1" "$2" click 1; sleep 1; }
shot() { timeout 5 import -window root "$S/$1.png"; }
answer() { printf '%s\n' "$1" > "$fixture/answer"; }
calls() { [[ $(cut -d' ' -f1 "$fixture/calls" | tr '\n' ' ') == "$1" ]] || { shot update-falla; fail "se pidió: $(tr '\n' ';' < "$fixture/calls"), esperaba $1"; }; }
mkdir -m 700 -p "$XDG_CONFIG_HOME/wyss-console"
(umask 077; cat > "$XDG_CONFIG_HOME/wyss-console/preferences.json" <<'PREFS'
{"schema_version": 3, "interface": {"landing_page": "console", "theme": "dark", "language": "es"},
 "terminal": {"font_size": 16, "scrollback": 5000, "cursor_style": "block", "cursor_blink": false},
 "events": {"time_format": "system", "default_filter": "all"}}
PREFS
)
start_host
run_window app.log "$B"
sleep 2
timeout 3 xdotool windowsize "$W" 1200 800
sleep 1
click 25 775; click 120 466
shot update-0-abre
x=${WYSS_UPDATE_X:-1068} y=${WYSS_UPDATE_Y:-612}
answer '{"ok":{"version":null}}'; click "$x" "$y"; shot update-1-al-dia; calls "check "
answer '{"err":{"code":"offline"}}'; click "$x" "$y"; shot update-2-sin-red; calls "check check "
answer '{"ok":{"version":"9.9.9"}}'; click "$x" "$y"; shot update-3-hay
answer '{"err":{"code":"not_run\ninstall.sh: faltan bibliotecas de ejecución. Instalá GTK4 compatible"}}'; click "$x" "$y"; shot update-4-falla
calls "check check check install "
answer '{"ok":{"version":"9.9.9"}}'; click "$x" "$y"; shot update-5-instalada
click "$x" "$y"                   # Apagado: no se instala dos veces desde la misma ventana.
calls "check check check install install "
echo PASS
