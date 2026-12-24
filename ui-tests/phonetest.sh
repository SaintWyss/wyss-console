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
click 25 775; click 120 221; sleep 1            # Ajustes, Celulares
timeout 5 import -window root "$S/phones-off.png"
click 1144 130; sleep 1.5                       # interruptor
[[ $(ctl status | get ok enabled) == true ]] || fail "el interruptor no activó el acceso (ver $S/phones-off.png)"
click 1100 209                                  # Vincular celular
for ((i = 0; i < 40; i++)); do [[ $(ctl status | get ok seconds) == null ]] || break; sleep 0.5; done
sleep 1.5; timeout 5 import -window root "$S/phones-code.png"
click 653 470                                   # Copiar código
code=$(timeout 3 xclip -selection clipboard -o || true)
[[ $code == WYSS1* && ${#code} == 133 ]] || fail "no se copió el código (ver $S/phones-code.png)"
"$phone" key pair "$code" "Moto de prueba" > paired.json & pair=$!
for ((i = 0; i < 40; i++)); do [[ $(ctl status | get ok waiting) == null ]] || break; sleep 0.5; done
sleep 1.5; timeout 5 import -window root "$S/phones-confirm.png"
[[ $(ctl status | get ok phones) == "[]" ]] || fail "quedó vinculado sin que el dueño aceptara"
click 420 372                                   # Vincular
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
ctl remove "$(ctl status | get ok phones 0 id)" >/dev/null
[[ $("$phone" key call "$id" term_list '{}' | get err code) == not_linked ]] || fail "un celular quitado siguió entrando"
echo "OK celulares: apagado de fábrica, código, confirmación, escritura, tamaño y corte"
