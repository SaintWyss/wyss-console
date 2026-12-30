#!/usr/bin/env bash
# Ventana «New skill»: «Select all» marca y desmarca todo, queda a medias si falta alguno y se guarda.
# Uso: arrivalstest.sh R binario capturas
set -euo pipefail
R=$1 B=$2 S=$(realpath -m -- "$3")
source "$(dirname -- "${BASH_SOURCE[0]}")/common.sh"
mkdir -p "$S" "$XDG_CONFIG_HOME/wyss-console/launch"
[[ -z ${WYSS_TEST_GTK:-} ]] || cp -r -- "$WYSS_TEST_GTK" "$XDG_CONFIG_HOME/gtk-4.0"
skill() {
    mkdir -p "$HOME/.claude/skills/$1"
    printf -- '---\nname: %s\ndescription: skill inventada\n---\n' "$1" >"$HOME/.claude/skills/$1/SKILL.md"
}
for n in uno dos tres; do
    printf 'name = "Lanzamiento %s"\ndirectory = "~"\n\n[session]\nagent = "claude_code"\npermission = "ask"\n' "$n" \
        >"$XDG_CONFIG_HOME/wyss-console/launch/$n.toml"
done
click() { timeout 3 xdotool mousemove --window "$D" "$1" "$2" click 1; sleep 0.7; }
shot() { timeout 5 import -window "$D" "$S/$1.png"; }
skill vieja
start_host
run_window app.log "$B"
sleep 2
timeout 3 xdotool windowsize "$W" 1200 800
sleep 1
timeout 3 xdotool mousemove --window "$W" 24 120 click 1    # Workspace: la primera mirada no avisa
sleep 3
skill nueva; skill otra
dialog() {
    D=$(timeout 12 xdotool search --sync --onlyvisible --name '^New skill$' | head -1)
    [[ -n $D ]] || fail "no apareció la ventana"
    sleep 1
}
closed() {
    for ((i = 0; i < 40; i++)); do
        [[ -n $(timeout 3 xdotool search --onlyvisible --name '^New skill$' 2>/dev/null) ]] || return 0
        sleep 0.2
    done
    fail "no se cerró al guardar (ver $S)"
}
# Cuántos lanzamientos guardados tienen prendida la skill.
having() {
    python3 -I - "$XDG_DATA_HOME/wyss-console/arsenal/environment.json" "$1" <<'PY'
import json, sys
def specs(value):
    if isinstance(value, dict):
        if "skills_on" in value:
            yield value["skills_on"]
        value = list(value.values())
    if isinstance(value, list):
        for item in value:
            yield from specs(item)
print(sum(sys.argv[2] in on for on in specs(json.load(open(sys.argv[1])))))
PY
}
dialog                            # sin selección guardada, los tres cargan todo
shot arrivals-1-todas
click 34 130                      # falta uno: queda a medias
shot arrivals-2-medias
click 34 68                       # de a medias a todas
shot arrivals-3-todas
click 34 68                       # de todas a ninguna
shot arrivals-4-ninguna
click 367 358                     # Save
closed
[[ $(having vieja) == 3 && $(having nueva) == 0 && $(having otra) == 0 ]] ||
    fail "ninguna: vieja=$(having vieja) nueva=$(having nueva) otra=$(having otra)"
sleep 2
skill tercera
dialog                            # con selección guardada, llega apagada en los tres
shot arrivals-5-llega-apagada
click 34 68
shot arrivals-6-todas
click 367 234                     # Save: una sola skill, ventana más baja
closed
[[ $(having tercera) == 3 ]] || fail "todas: tercera=$(having tercera)"
echo PASS
