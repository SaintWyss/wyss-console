#!/usr/bin/env bash
# Informe del proyecto: el botón escribe el pedido en la terminal del agente, sin Enter, y la
# página muestra sola cada capítulo que llega.
# Coordenadas de una ventana de 1200x800; si cambia el diseño de la página, ajustarlas.
set -eu
R=$1 B=$2 S=$(realpath -m -- "$3")
source "$(dirname "$0")/common.sh"
mkdir -p "$S" "$HOME/.local/bin" "$HOME/app" "$XDG_CONFIG_HOME/wyss-console/launch"
git -C "$HOME/app" init -q
echo 'La cuota es por mes.' >"$HOME/app/LEEME.md"
export PATH="$HOME/.local/bin:$PATH"
cat >"$HOME/.local/bin/claude" <<'PY'
#!/usr/bin/python3 -I
import os, sys, tty
if "--settings" not in sys.argv:
    print("2.1.357 (Claude Code)")
    sys.exit()
tty.setraw(0)
with open(f"{__file__.rsplit('/home/', 1)[0]}/escrito", "ab", buffering=0) as out:
    while data := os.read(0, 4096):
        out.write(data)
PY
chmod 755 "$HOME/.local/bin/claude"
printf 'name = "App"\ndirectory = "~/app"\n[session]\nagent = "claude_code"\npermission = "ask"\n' >"$XDG_CONFIG_HOME/wyss-console/launch/app.toml"
start_host
WYSS_CONSOLE_DEMO=open:app run_window report.log "$B"; sleep 4
timeout 3 xdotool windowsize "$W" 1200 800; sleep 1
click() { timeout 3 xdotool mousemove --window "$W" "$1" "$2" click 1; sleep 1.5; }
shot() { timeout 5 import -window root "$S/informe-$1.png"; }
click 25 56                       # Project report
shot vacio
[[ -f "$fixture/escrito" ]] || fail "control: el agente falso no arrancó (ver $S/informe-vacio.png)"
grep -q 'report guide' "$fixture/escrito" && fail "control: el pedido ya estaba escrito"
click 623 478                     # Generate report
shot pedido
grep -q 'wyss-panel report guide' "$fixture/escrito" || fail "el botón no escribió el pedido (ver $S/informe-vacio.png)"
[[ $(tr -d '\n\r' <"$fixture/escrito" | wc -c) == $(wc -c <"$fixture/escrito") ]] || fail "el pedido se envió sin que nadie apriete Enter"
click 25 56
shot antes
printf '%s' '{"blocks":[{"type":"text","title":"Qué es","paragraph":"","points":[{"text":"La cuota es mensual","cite":{"file":"LEEME.md","text":"La cuota es por mes."}}]}]}' |
    (cd "$HOME/app" && "$B" panel report set overview) || fail "no aceptó el capítulo"
sleep 2.5
shot capitulo
n=$(compare -metric AE "$S/informe-antes.png" "$S/informe-capitulo.png" null: 2>&1 || true); n=${n%% *}
(( ${n%%.*} > 5000 )) || fail "el capítulo no apareció solo (ver $S/informe-capitulo.png)"
echo "OK informe: el botón escribe el pedido sin enviarlo y el capítulo aparece solo"
