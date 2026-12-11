#!/usr/bin/env bash
# Una terminal que terminó con la ventana cerrada conserva su lugar en el host hasta que se abre otra ventana,
# que lo libera: al reabrir queda una terminal nueva en marcha y no la terminada.
set -eu
R=$1 B=$2 S=$(realpath -- "$3")
source "$(dirname "$0")/common.sh"
mkdir -p "$S"
start_host
run_window slot1.log "$B"; sleep 2
[[ $(terminals | wc -l) == 1 ]] || fail "control: la ventana debía abrir una terminal y hay $(terminals | wc -l)"
read -r old _ <<<"$(terminals)"
stop_window
sleep 1
pkill -KILL -P "$host_pid"   # el shell de la terminal termina con la ventana cerrada
sleep 1.5
[[ $(terminals) == "$old exited" || $(terminals) == "$old failed" ]] || fail "control: la terminada debía seguir en el host con la ventana cerrada y hay: $(terminals | tr '\n' ';')"
run_window slot2.log "$B"; sleep 3
now=$(terminals)
[[ $(wc -l <<<"$now") == 1 ]] || fail "tras reabrir el host tiene: $(tr '\n' ';' <<<"$now"); debía quedar solo la nueva"
read -r id state <<<"$now"
[[ $id != "$old" && $state == running ]] || fail "tras reabrir queda «$now» y debía ser una terminal nueva en marcha (la vieja era $old)"
echo "OK lugar liberado al reabrir: $old (terminada) -> $id ($state)"
