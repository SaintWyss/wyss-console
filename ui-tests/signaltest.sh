#!/usr/bin/env bash
# Signo de la pestaña de un agente (trabajando, terminó, espera algo) y orden del menú Launch.
# Un `claude` falso corre los hooks que Wyss le pasó en --settings, uno por cada evento pedido.
set -eu
R=$1 B=$2 S=$(realpath -m -- "$3")
source "$(dirname "$0")/common.sh"
mkdir -p "$S" "$HOME/.local/bin" "$HOME/app/.git" "$HOME/notas" "$XDG_CONFIG_HOME/wyss-console/launch"
export PATH="$HOME/.local/bin:$PATH" WYSS_TEST_EVENTS="$fixture/eventos"
mkfifo "$WYSS_TEST_EVENTS"
cat >"$HOME/.local/bin/claude" <<'PY'
#!/usr/bin/python3 -I
import json, subprocess, sys
events = f"{__file__.rsplit('/home/', 1)[0]}/eventos"
args = sys.argv[1:]
if "--settings" not in args:
    print("2.1.357 (Claude Code)")
    sys.exit()
hooks = json.load(open(args[args.index("--settings") + 1]))["hooks"]
session = args[args.index("--session-id") + 1]
print("listo", flush=True)
while True:
    for line in open(events):
        name, _, tool = line.strip().partition(":")
        data = {"session_id": session, "hook_event_name": name, "tool_name": tool or None}
        for group in hooks[name]:
            for hook in group["hooks"]:
                subprocess.run(hook["command"], shell=True, input=json.dumps(data).encode(), check=True)
        print(name, tool, flush=True)
PY
chmod 755 "$HOME/.local/bin/claude"
launch() { printf 'name = "%s"\ndirectory = "%s"\n%s\n' "$2" "$3" "$4" >"$XDG_CONFIG_HOME/wyss-console/launch/$1.toml"; }
session=$'[session]\nagent = "claude_code"\npermission = "ask"'
launch app "App" "~/app" "$session"
launch notas "Notas del equipo" "~/notas" "$session"
launch zeta "Zeta actualizar" "~" $'template = "system-update"\ncommands = ["true"]'
start_host
# Un servicio de avisos falso: anota cada aviso y, cuando se le pide, simula el clic en el último.
cat >"$fixture/avisos.py" <<'PY'
import sys
import gi
from gi.repository import Gio, GLib
log, click = sys.argv[1:]
XML = """<node><interface name="org.freedesktop.Notifications">
<method name="GetCapabilities"><arg type="as" direction="out"/></method>
<method name="GetServerInformation"><arg type="s" direction="out"/><arg type="s" direction="out"/><arg type="s" direction="out"/><arg type="s" direction="out"/></method>
<method name="CloseNotification"><arg type="u" direction="in"/></method>
<method name="Notify"><arg type="s" direction="in"/><arg type="u" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="as" direction="in"/><arg type="a{sv}" direction="in"/><arg type="i" direction="in"/><arg type="u" direction="out"/></method>
<signal name="ActionInvoked"><arg type="u"/><arg type="s"/></signal>
</interface></node>"""
last = 0
def called(bus, sender, path, interface, method, args, call):
    global last
    if method == "GetCapabilities":
        call.return_value(GLib.Variant("(as)", (["actions", "body"],)))
    elif method == "GetServerInformation":
        call.return_value(GLib.Variant("(ssss)", ("falso", "wyss", "1", "1.2")))
    elif method == "Notify":
        last += 1
        with open(log, "a") as out:
            print(args[3], args[4], sep="|", file=out)
        call.return_value(GLib.Variant("(u)", (last,)))
    else:
        call.return_value(None)
bus = Gio.bus_get_sync(Gio.BusType.SESSION)
bus.register_object("/org/freedesktop/Notifications", Gio.DBusNodeInfo.new_for_xml(XML).interfaces[0], called, None, None)
Gio.bus_own_name_on_connection(bus, "org.freedesktop.Notifications", Gio.BusNameOwnerFlags.NONE, None, None)
def poll():
    import os
    if os.path.exists(click):
        os.remove(click)
        bus.emit_signal(None, "/org/freedesktop/Notifications", "org.freedesktop.Notifications", "ActionInvoked", GLib.Variant("(us)", (last, "default")))
    return True
GLib.timeout_add(200, poll)
GLib.MainLoop().run()
PY
: >"$fixture/avisos.log"
notices() { wc -l <"$fixture/avisos.log"; }
WYSS_CONSOLE_DEMO=open:app run_window signal.log sh -c 'python3 -I "$1" "$2" "$3" & sleep 1; exec "$4"' sh "$fixture/avisos.py" "$fixture/avisos.log" "$fixture/clic" "$B"; sleep 4
timeout 3 xdotool windowsize "$W" 1200 800; sleep 1
# Píxeles verdes y ámbar en el comienzo de la segunda pestaña: el signo va pegado al nombre.
shot() {
    timeout 5 import -window root -crop 250x40+48+0 +repage "$S/signo-$1.png"
    green=$(magick "$S/signo-$1.png" -fuzz 12% -fill black +opaque '#5ee39a' -fill white -opaque '#5ee39a' -format '%[fx:int(mean*w*h+.5)]' info:)
    amber=$(magick "$S/signo-$1.png" -fuzz 12% -fill black +opaque '#f5c044' -fill white -opaque '#f5c044' -format '%[fx:int(mean*w*h+.5)]' info:)
}
state() {
    local name=$1 want=$2 event
    shift 2
    for event in "$@"; do timeout 5 sh -c 'echo "$1" >"$2"' sh "$event" "$WYSS_TEST_EVENTS" || fail "el agente falso no escucha"; sleep 0.4; done
    sleep 3
    shot "$name"
    case $want in
        verde) [[ $green -gt 5 && $amber -le 5 ]] ;;
        ambar) [[ $amber -gt 5 && $green -le 5 ]] ;;
        nada) [[ $green -le 5 && $amber -le 5 ]] ;;
    esac || fail "$name: se esperaba $want (verde $green, ámbar $amber; ver $S/signo-$name.png)"
}
state inicio nada
state trabajando nada UserPromptSubmit
cp "$S/signo-trabajando.png" "$S/giro-1.png"; sleep 0.3; shot giro-2
cmp -s <(magick "$S/giro-1.png" rgb:-) <(magick "$S/signo-giro-2.png" rgb:-) && fail "el signo de trabajando no se mueve"
state pregunta ambar PreToolUse:AskUserQuestion
state respondida nada PostToolUse:AskUserQuestion
state rechazada nada PreToolUse:ExitPlanMode PostToolBatch
state termino verde Stop
state cortado nada UserPromptSubmit Interrupt
# La raya clara de la pestaña activa: bajo «App» (la segunda) o no.
on_app() {
    timeout 5 import -window root -crop 60x3+230+41 +repage "$S/activa.png"
    [[ $(magick "$S/activa.png" -colorspace gray -threshold 60% -format '%[fx:mean>0.2?1:0]' info:) == 1 ]]
}
on_app || fail "control: App tiene que estar activa (ver $S/activa.png)"
timeout 3 xdotool windowfocus "$W"; sleep 0.5
before=$(notices)
state mirando verde UserPromptSubmit Stop
[[ $(notices) == "$before" ]] || fail "avisó de la pestaña que se está mirando"
timeout 3 xdotool key ctrl+shift+1; sleep 1
on_app && fail "Ctrl+Shift+1 no fue a la primera pestaña"
state aviso ambar UserPromptSubmit PreToolUse:AskUserQuestion
[[ $(tail -1 "$fixture/avisos.log") == "App|"?* && $(notices) == $((before + 1)) ]] || fail "sin aviso de la pregunta: $(cat "$fixture/avisos.log")"
touch "$fixture/clic"; sleep 1.5
on_app || fail "el clic en el aviso no abrió su pestaña"
timeout 3 xdotool key ctrl+shift+1; sleep 1
on_app && fail "Ctrl+Shift+1 no volvió a la primera pestaña"
timeout 3 xdotool key ctrl+shift+a; sleep 1
on_app || fail "Ctrl+Shift+A no fue a la pestaña que espera"
stop_window
WYSS_CONSOLE_DEMO=launch-menu run_window signalmenu.log "$B"; sleep 2.5
timeout 5 import -window root "$S/launch-orden.png"
echo "OK signo de pestaña (mirar el orden del menú en $S/launch-orden.png)"
