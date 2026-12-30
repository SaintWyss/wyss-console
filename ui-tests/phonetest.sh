#!/usr/bin/env bash
# Ajustes → Celulares contra un celular simulado (remote/examples/phone.rs) y la red pública de iroh:
# activar, mostrar el código, aceptar, escribir en una terminal viva, quitar. Necesita internet.
# Uso: phonetest.sh R B CAPTURAS (con remote/ compilado, incluido el ejemplo, en el mismo target).
set -eu
R=$1 S=$(realpath -m -- "$3") phone=$(realpath -- "${2%/*}/examples/phone")
B=$2
source "$(dirname "$0")/common.sh"
mkdir -p "$S"
ctl() { "${B%/*}/wyss-remote" ctl "$@"; }
get() { python3 -I -c 'import json,sys; v=json.load(sys.stdin)
for k in sys.argv[1:]: v=v[int(k)] if k.isdigit() else v[k]
print(json.dumps(v) if not isinstance(v,str) else v)' "$@"; }
trap 'ctl off >/dev/null 2>&1 || true; cleanup' EXIT
start_host
run_window phone.log "$B"; sleep 2
timeout 3 xdotool windowsize "$W" 1200 800; sleep 1
click() { timeout 3 xdotool mousemove --window "$W" "$1" "$2" click 1; sleep 1; }
[[ $(ctl status | get ok enabled) == false ]] || fail "el acceso tiene que venir apagado"
click 25 775; click 120 322; sleep 1            # Ajustes, Celulares
timeout 5 import -window root "$S/phones-off.png"
click 1126 133; sleep 1.5                       # interruptor
[[ $(ctl status | get ok enabled) == true ]] || fail "el interruptor no activó el acceso (ver $S/phones-off.png)"
click 1063 208                                  # Vincular celular
for ((i = 0; i < 40; i++)); do [[ $(ctl status | get ok seconds) == null ]] || break; sleep 0.5; done
sleep 1.5; timeout 5 import -window root "$S/phones-code.png"
click 671 440                                   # Copiar código
code=$(timeout 3 xclip -selection clipboard -o || true)
[[ $code == WYSS1* && ${#code} == 133 ]] || fail "no se copió el código (ver $S/phones-code.png)"
"$phone" key pair "$code" "Moto de prueba" > paired.json & pair=$!
for ((i = 0; i < 40; i++)); do [[ $(ctl status | get ok waiting) == null ]] || break; sleep 0.5; done
sleep 1.5; timeout 5 import -window root "$S/phones-confirm.png"
[[ $(ctl status | get ok phones) == "[]" ]] || fail "quedó vinculado sin que el dueño aceptara"
click 502 405                                   # Vincular
wait "$pair"; id=$(get ok id < paired.json) || fail "no vinculó: $(cat paired.json) (ver $S/phones-confirm.png)"
sleep 1.5; timeout 5 import -window root "$S/phones-linked.png"
tid=$("$phone" key call "$id" term_list '{}' | get ok 0 terminal terminal_id)
bytes=$(printf 'expr 40 + 2 > "$HOME/celu"\r' | python3 -I -c 'import sys;print(list(sys.stdin.buffer.read()))')
"$phone" key call "$id" term_write "{\"terminal_id\":\"$tid\",\"data\":$bytes}" >/dev/null
sleep 1; [[ $(cat "$HOME/celu" 2>/dev/null) == 42 ]] || fail "lo escrito desde el celular no llegó"
[[ $("$phone" key call "$id" shutdown '{}' | get err code) == not_allowed ]] || fail "el celular pudo pedir shutdown"
[[ $("$phone" intruso call "$id" term_list '{}' | get err code) == not_linked ]] || fail "entró un celular sin vincular"
# Otro le cambia el tamaño a la terminal: al escribir en la ventana vuelve el de la ventana.
host() { python3 -I -c 'import json,socket,struct,sys
s=socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); b=json.dumps({"op":sys.argv[2],"params":json.loads(sys.argv[3])}).encode()
s.sendall(struct.pack(">I",len(b))+b); print(s.recv(struct.unpack(">I",s.recv(4,socket.MSG_WAITALL))[0],socket.MSG_WAITALL).decode())' "$XDG_RUNTIME_DIR/wyss-console/host.sock" "$@"; }
cols() { host term_status "{\"terminal_id\":\"$tid\"}" | get ok size cols; }
own=$(cols); host term_resize "{\"terminal_id\":\"$tid\",\"size\":{\"rows\":20,\"cols\":44}}" >/dev/null
sleep 1.5; [[ $(cols) == 44 ]] || fail "control: el tamaño ajeno no quedó puesto: $(cols), era $own"
click 25 24; click 600 400; timeout 3 xdotool key a; sleep 1.5; timeout 5 import -window root "$S/phones-back.png"
[[ $(cols) == "$own" ]] || fail "la ventana no recuperó su tamaño al escribir: $(cols), era $own"
# Lo que abre el celular aparece como pestaña, sin mover la que se está usando, y se va con su terminal.
call() { "$phone" key call "$id" "$@"; }
tabs() { python3 -I -c 'import json,sys;print(open(sys.argv[1]).read().count(sys.argv[2]))' "$XDG_STATE_HOME/wyss-console/session.json" "$1" 2>/dev/null || echo 0; }
new=$(call term_create '{"size":{"rows":24,"cols":80},"cwd":"/etc"}' | get ok terminal_id)
[[ $(host term_status "{\"terminal_id\":\"$new\"}" | get ok cwd) == "$HOME" ]] || fail "la terminal nueva no abrió en la carpeta personal"
sleep 6; timeout 5 import -window root "$S/phones-adopted.png"
timeout 3 xdotool type 'pwd > "$HOME/foco-$PPID"'; timeout 3 xdotool key ctrl+c
folder="$XDG_CONFIG_HOME/wyss-console/launch"; mkdir -p -m 700 "${folder%/*}"; mkdir -p "$folder"
printf 'name = "Sin aprobar"\ndirectory = "~"\ncommands = ["touch $HOME/no-debia"]\n' > "$folder/ajeno.toml"
call launches '{}' > launches.json; [[ $(get ok 0 id < launches.json) == ajeno ]] || fail "no llegaron los lanzamientos: $(cat launches.json)"
[[ $(call launch '{"id":"ajeno"}' | get err code) == needs_approval ]] || fail "un lanzamiento sin aprobar no pidió la PC: $(call launch '{"id":"ajeno"}')"
[[ $(call launch '{"id":"../../../etc/passwd"}' | get err code) == refused ]] || fail "aceptó una ruta como lanzamiento"
sleep 1; [[ ! -e $HOME/no-debia ]] || fail "corrió sin aprobación"
# Las páginas: el proyecto de un lanzamiento con su informe, y nada que no sea un capítulo o un lanzamiento.
mkdir -p "$HOME/app"; git -C "$HOME/app" init -q; echo 'La cuota es por mes.' > "$HOME/app/LEEME.md"
printf 'name = "App"\ndirectory = "~/app"\n[session]\nagent = "claude_code"\n' > "$folder/app.toml"
printf '%s' '{"blocks":[{"type":"text","title":"Qué es","points":[{"text":"La cuota es mensual","cite":{"file":"LEEME.md","text":"La cuota es por mes."}}]}]}' |
    (cd "$HOME/app" && "$B" panel report set overview) >/dev/null
[[ $(call projects '{}' | get ok 0 name) == App ]] || fail "no llegó el proyecto: $(call projects '{}')"
[[ $(call projects '{}' | get ok 0 changed) == 0 && $(call projects '{}' | get ok 0 map) == false ]] || fail "el estado del informe no llegó: $(call projects '{}')"
[[ $(call project '{"id":"app"}' | get ok chapters 0 name) == "Visión general" ]] || fail "no llegó el informe"
[[ $(call chapter '{"id":"app","name":"overview"}' | get ok blocks 0 points 0 cite) == LEEME.md:1 ]] || fail "no llegó el capítulo"
[[ $(call chapter '{"id":"app","name":"../overview"}' | get err code) == bad_request ]] || fail "aceptó una ruta como capítulo"
[[ $(call project '{"id":"../app"}' | get err code) == bad_request ]] || fail "aceptó una ruta como proyecto"
mkdir -p "$HOME/otra"; git -C "$HOME/otra" init -q
[[ $(call launch "{\"id\":\"app\",\"root\":\"$HOME/otra\"}" | get err code) == moved ]] || fail "abrió otro proyecto con el pedido"
[[ $(call launch "{\"id\":\"app\",\"root\":\"$HOME/app\"}" | get ok title) == App ]] || fail "no abrió el proyecto del pedido"
call arsenal '{}' | python3 -I -c 'import json,sys; assert all(e["area"] and e["group"] for e in json.load(sys.stdin)["ok"])' || fail "no llegó Arsenal"
[[ $(call presets '{}' | get ok presets) == "[]" ]] || fail "sin biblioteca no tenía que haber presets"
# Los ajustes: solo valores conocidos, y la ventana abierta toma el cambio.
changed=$(call setting '{"name":"theme","value":"nord"}')
[[ $(get ok 0 value <<< "$changed" 2>/dev/null) == nord ]] || fail "no cambió el tema: $changed"
sleep 2; timeout 5 import -window root "$S/phones-theme.png"
[[ $(call setting '{"name":"font","value":"99"}' | get err code) == bad_request ]] || fail "aceptó un tamaño fuera de rango"
[[ $(magick "$S/phones-theme.png" -format '%[hex:p{600,400}]' info:) == 2E3440* ]] || fail "la ventana no tomó el tema (ver $S/phones-theme.png)"
before=$(terminals | wc -l)
call term_close "{\"terminal_id\":\"$new\"}" >/dev/null
sleep 4; timeout 5 import -window root "$S/phones-closed.png"
[[ $(terminals | wc -l) == $((before - 1)) ]] || fail "la terminal cerrada sigue en el host"
ctl remove "$(ctl status | get ok phones 0 id)" >/dev/null
[[ $("$phone" key call "$id" term_list '{}' | get err code) == not_linked ]] || fail "un celular quitado siguió entrando"
echo "OK celulares: apagado de fábrica, código, confirmación, escritura, tamaño, abrir, cerrar y corte"
