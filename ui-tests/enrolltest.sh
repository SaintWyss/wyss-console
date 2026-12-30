#!/usr/bin/env bash
# Una skill nueva entra sola en Arsenal: biblioteca, grupo, casos y ficha en los dos idiomas.
# Uso: enrolltest.sh R binario [capturas]
set -euo pipefail
R=$1 B=$2
source "$(dirname -- "${BASH_SOURCE[0]}")/common.sh"
export WYSS_ARSENAL_ENROLL=on
mkdir -p "$HOME/.local/bin"
export PATH="$HOME/.local/bin:$PATH" FAKE="$fixture/claude"
mkdir "$FAKE"
# Un `claude` falso: anota cada pedido y responde la ficha, salvo que haya un archivo `falla`.
cat >"$HOME/.local/bin/claude" <<'PY'
#!/usr/bin/env python3
import json, os, pathlib, sys, time
base = pathlib.Path(os.environ["FAKE"])
name = json.load(sys.stdin)["skill"]["name"]
with open(base / "pedidos", "a") as log:
    log.write(name + "\n")
time.sleep(3)
if (base / "falla").exists():
    sys.exit(1)
sheet = {"title": f"Hace {name}", "type": "Skill", "duties": ["Una cosa."], "automatic": "Siempre.",
         "uses": [["Probar", f"`/{name}`", "Algo"]], "steps": ["Pedila."]}
print(json.dumps({"theme": "testing", "es": sheet, "en": sheet, "join": [],
                  "cases": [{"title": f"Usar {name}", "command": f"/{name}", "delivers": "Algo"}]}))
PY
chmod 755 "$HOME/.local/bin/claude"
skill() {
    mkdir -p "$HOME/.claude/skills/$1"
    printf -- '---\nname: %s\ndescription: skill inventada\n---\nTexto.\n' "$1" >"$HOME/.claude/skills/$1/SKILL.md"
}
go() { timeout 3 xdotool mousemove --window "$W" "$1" "$2" click 1; sleep 2; }
S=$(realpath -m -- "${3:-$fixture/capturas}"); mkdir -p "$S"
data="$XDG_DATA_HOME/wyss-console/arsenal"
has() { [[ -f "$data/$1" ]] && grep -q "$2" "$data/$1"; }
# Espera hasta 25 s a que se cumpla.
until_ok() { local i; for ((i = 0; i < 125; i++)); do "$@" && return; sleep 0.2; done; return 1; }
library() { python3 -I -c 'import sqlite3,sys; print(sqlite3.connect(f"file:{sys.argv[1]}?mode=ro",uri=True).execute("select count(*) from capability where name=?",(sys.argv[2],)).fetchone()[0])' "$data/arsenal.sqlite" "$1"; }
start_host
run_window app.log "$B"
timeout 3 xdotool windowsize "$W" 1200 800
sleep 1
go 24 120
skill una
until_ok test -s "$FAKE/pedidos" || fail "no se pidió la ficha"
sleep 1.2; timeout 5 import -window root "$S/alta-escribiendo.png"
until_ok has arsenal-sheets-en.json skill/una || fail "no llegó la ficha"
for f in arsenal-sheets.json arsenal-order.json arsenal-cases.json; do has "$f" skill/una || fail "falta en $f"; done
[[ $(library una) == 1 ]] || fail "no entró a la biblioteca"
[[ ! -e $data/arsenal-choices.json ]] || fail "eligió por el dueño"
sleep 4; timeout 5 import -window root "$S/alta-lista.png"
# Si el agente falla, se pide una sola vez, se dice y se puede reintentar.
touch "$FAKE/falla"; skill dos
until_ok grep -q dos "$FAKE/pedidos" || fail "no se pidió la segunda"
sleep 14; timeout 5 import -window root "$S/alta-sin-ficha.png"
[[ $(grep -c dos "$FAKE/pedidos") == 1 ]] || fail "repitió el pedido fallido"
! has arsenal-sheets.json skill/dos || fail "control: escribió una ficha fallida"
[[ $(library dos) == 1 ]] || fail "la segunda no entró a la biblioteca"
rm "$FAKE/falla"
go 254 125                        # «Write it»
until_ok has arsenal-sheets-en.json skill/dos || fail "reintentar no escribió la ficha"
[[ $(grep -c una "$FAKE/pedidos") == 1 ]] || fail "volvió a pedir la que ya estaba"
echo PASS
