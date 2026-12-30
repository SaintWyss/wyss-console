#!/usr/bin/env bash
# Informe del proyecto: el botón escribe el pedido en la terminal del agente, sin Enter, y la
# página muestra sola cada capítulo que llega. Si cambia un archivo citado, lo marca y pide solo
# ese capítulo. «Export PDF» guarda un PDF con su texto (usa pdftotext, de poppler).
# Coordenadas de una ventana de 1200x800; si cambia el diseño de la página, ajustarlas.
set -eu
R=$1 B=$2 S=$(realpath -m -- "$3")
source "$(dirname "$0")/common.sh"
mkdir -p "$S" "$HOME/.local/bin" "$HOME/app" "$XDG_CONFIG_HOME/wyss-console/launch"
git -C "$HOME/app" init -q
echo 'La cuota es por mes.' >"$HOME/app/LEEME.md"
echo 'Sin copia de respaldo.' >"$HOME/app/NOTAS.md"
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
export GDK_DEBUG=no-portals       # el diálogo de guardar, dentro de la prueba
WYSS_CONSOLE_DEMO=open:app run_window report.log "$B"; sleep 4
timeout 3 xdotool windowsize "$W" 1200 800; sleep 1
click() { timeout 3 xdotool mousemove --window "$W" "$1" "$2" click 1; sleep 1.5; }
shot() { timeout 5 import -window root "$S/informe-$1.png"; }
click 25 56                       # Project report
shot vacio
[[ -f "$fixture/escrito" ]] || fail "control: el agente falso no arrancó (ver $S/informe-vacio.png)"
grep -q 'report guide' "$fixture/escrito" && fail "control: el pedido ya estaba escrito"
click 25 24
click 1007 24                     # el botón de arriba: sin informe, lo pide entero
grep -q 'Write the technical report' "$fixture/escrito" || fail "el botón de arriba no pidió el informe (ver $S/informe-vacio.png)"
: >"$fixture/escrito"
click 25 56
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
printf '%s' '{"blocks":[{"type":"text","title":"Copia","points":[{"text":"No hay copia","cite":{"file":"NOTAS.md","text":"Sin copia de respaldo."}}]}]}' |
    (cd "$HOME/app" && "$B" panel report set risks) || fail "no aceptó el segundo capítulo"
echo 'Otra regla.' >>"$HOME/app/LEEME.md"
sleep 2.5
shot revisar
timeout 5 import -window root -crop 76x24+270+102 +repage "$S/informe-marca.png"
amber=$(magick "$S/informe-marca.png" -fuzz 12% -fill black +opaque '#f5c044' -fill white -opaque '#f5c044' -format '%[fx:int(mean*w*h+.5)]' info:)
(( amber > 5 )) || fail "sin marca en el capítulo que cita un archivo cambiado (ver $S/informe-revisar.png)"
asked='Update these chapters of the technical report of this project in English: overview. Run wyss-panel report guide and follow what it says'
for at in "1000 31" "1100 80" "1007 24"; do   # Update what changed, Update this chapter, el de arriba
    [[ $at != "1007 24" ]] || click 25 24
    : >"$fixture/escrito"
    # shellcheck disable=SC2086
    click $at
    [[ $(od -c "$fixture/escrito") == $(printf '%s' "$asked" | od -c) ]] || fail "pidió otra cosa: $(cat "$fixture/escrito") (ver $S/informe-revisar.png)"
    click 25 56
done
click 848 31                      # Export PDF
timeout 3 xdotool key ctrl+a; timeout 10 xdotool type --delay 20 "$fixture/informe.pdf"; sleep 0.5
timeout 3 xdotool key Return; sleep 2.5
shot pdf
pdftotext "$fixture/informe.pdf" - | grep -q 'La cuota es mensual' || fail "el PDF no tiene el texto del capítulo (ver $S/informe-pdf.png)"
(cd "$HOME/app" && "$B" panel report show overview | "$B" panel report set overview) >/dev/null || fail "show no da lo que set recibe"
(cd "$HOME/app" && "$B" panel report status) | grep -q '^overview: up to date' || fail "volver a guardar no quitó la marca"
click 25 24; : >"$fixture/escrito"
click 1007 24                     # al día: no pide nada y muestra el informe
shot aldia
[[ ! -s "$fixture/escrito" ]] || fail "pidió un informe que está al día"
# La raya clara junto al ícono del informe: es la pantalla abierta.
on=$(magick "$S/informe-aldia.png" -crop 4x10+4+51 +repage -colorspace gray -format '%[fx:maxima>0.6?1:0]' info:)
[[ $on == 1 ]] || fail "no mostró el informe (ver $S/informe-aldia.png)"
# El panel de proyecto se abre con Ctrl+Shift+P y se cierra con su ×.
click 25 24; shot sin-panel
timeout 3 xdotool key ctrl+shift+p; sleep 1.5; shot con-panel
click 1161 66 1; shot panel-cerrado
panel(){ magick "$S/informe-$1.png" -crop 330x400+850+80 +repage -colorspace gray -format '%[fx:maxima>0.6?1:0]' info:; }
[[ $(panel con-panel) == 1 && $(panel panel-cerrado) == "$(panel sin-panel)" ]] || fail "la × no cerró el panel de proyecto (ver $S/informe-panel-cerrado.png)"
echo "OK informe: pide sin enviar, muestra solo lo que llega, marca lo que cambió y exporta el PDF"
