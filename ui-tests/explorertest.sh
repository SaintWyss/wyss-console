#!/usr/bin/env bash
# Explorador: busca un archivo, lo elige y lo escribe en la terminal, sin Enter; en el lector elige
# renglones con los números y escribe solo esos; marca dos y los escribe juntos. Un archivo creado
# con la pantalla abierta aparece solo.
# Coordenadas de una ventana de 1200x800; si cambia el diseño de la página, ajustarlas.
set -eu
R=$1 B=$2 S=$(realpath -m -- "$3")
source "$(dirname "$0")/common.sh"
A="$HOME/app"
mkdir -p "$S" "$A"/apps/{web/src/modulos/ventas,api/src/modules/ventas/{http,application,domain}}
echo "import { api } from './api'; api.get('/v1/pedidos');" >"$A/apps/web/src/modulos/ventas/Pedidos.tsx"
cat >"$A/apps/api/src/modules/ventas/http/pedidos.controller.ts" <<'TS'
import { Pedidos } from '../application/pedidos.js';
@Controller('v1/pedidos')
export class PedidosController {
  constructor(private readonly pedidos: Pedidos) {}
  @Get() lista() { return this.pedidos.lista(); }
}
TS
echo "import { total } from '../domain/total.js'; export class Pedidos { lista() {} }" >"$A/apps/api/src/modules/ventas/application/pedidos.ts"
echo 'export const total = 1;' >"$A/apps/api/src/modules/ventas/domain/total.ts"
git -C "$A" init -q
git -C "$A" add .
# De hace tiempo: lo de hoy saldría todo como nuevo.
GIT_COMMITTER_DATE="2026-01-01T12:00:00" git -C "$A" -c user.name=t -c user.email=t@t -c commit.gpgsign=false commit -qm x
cat >"$fixture/anota" <<'PY'
#!/usr/bin/python3 -I
import os, tty
tty.setraw(0)
with open(f"{os.path.dirname(__file__)}/escrito", "ab", buffering=0) as out:
    while data := os.read(0, 4096):
        out.write(data)
PY
chmod 755 "$fixture/anota"
start_host
run_window explorer.log "$B"; sleep 2
timeout 3 xdotool windowsize "$W" 1200 800; sleep 1
timeout 3 xdotool windowfocus "$W" 2>/dev/null || true
click() { timeout 3 xdotool mousemove --window "$W" "$1" "$2" click 1; sleep 1; }
key() { timeout 3 xdotool key "$1"; sleep 0.6; }
shot() { timeout 5 import -window root "$S/explorador-$1.png"; }
wrote() {
    local got; got=$(cat "$fixture/escrito"; printf x); got=${got%x}   # un Enter al final también cuenta
    [[ $got == "$1" ]] || fail "$2: llegó «$got», esperaba «$1» (ver $S)"
    : >"$fixture/escrito"
}
find_file() { click 25 88; key ctrl+f; key ctrl+a; timeout 5 xdotool type --delay 30 "$1"; sleep 1; key Return; sleep 0.6; }
click 600 400
timeout 5 xdotool type --delay 20 "cd ~/app && exec $fixture/anota"; key Return; sleep 2.5
[[ -f "$fixture/escrito" ]] || fail "control: la terminal no arrancó el programa que anota"
click 25 88; sleep 2
shot todo
find_file pedidos.controller
shot archivo
click 1050 156                    # Escribir en la terminal
wrote 'apps/api/src/modules/ventas/http/pedidos.controller.ts ' "escribir el archivo"
find_file pedidos.controller
click 980 122                     # Ver código
shot codigo
timeout 5 xdotool mousemove --window "$W" 768 190 mousedown 1 mousemove --window "$W" 768 206 mousemove --window "$W" 768 224 mouseup 1; sleep 0.8
echo "// otro" >>"$A/apps/web/src/modulos/ventas/Pedidos.tsx"   # el agente trabaja mientras se lee
sleep 4.5
shot renglones
click 896 126                     # Escribir en la terminal, desde el lector
wrote 'apps/api/src/modules/ventas/http/pedidos.controller.ts:2-4 ' "escribir renglones"
click 25 88; key Escape
echo 'export const nuevo = 1;' >"$A/apps/api/src/modules/ventas/domain/recien.ts"
sleep 4.5
find_file recien
shot nuevo
click 1120 122                    # Marcar
find_file total.ts
click 1120 122
shot marcados
click 480 31                      # Escribir 2 marcados
wrote 'apps/api/src/modules/ventas/domain/recien.ts apps/api/src/modules/ventas/domain/total.ts ' "escribir los marcados"
# Borrar el último archivo de la lista mientras se lee no cierra la ventana.
find_file Pedidos.tsx
click 980 122
shot por-borrar
rm "$A/apps/web/src/modulos/ventas/Pedidos.tsx"; sleep 4.5
shot borrado
timeout 3 xdotool getwindowname "$W" >/dev/null || fail "se cerró al borrar el archivo que se leía"
grep -iE 'panicked|Gtk-CRITICAL' "$fixture/explorer.log" | grep -v 'a11y' && fail "la ventana avisó errores"
echo "ok: el explorador escribe archivos, renglones y marcados, y ve lo nuevo"
