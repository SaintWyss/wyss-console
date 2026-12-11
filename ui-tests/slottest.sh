#!/usr/bin/env bash
# Una terminal que terminó con la ventana cerrada conserva su lugar en el host hasta que se abre otra ventana,
# que lo libera: al reabrir quedan las terminales vivas y no la terminada.
set -eu
R=$1 B=$2 S=$(realpath -- "$3")
source "$(dirname "$0")/common.sh"
mkdir -p "$S"
start_host
run_window slot1.log "$B"; sleep 2
test "$(request term_list)" = 1
stop_window
sleep 1
pkill -KILL -P "$host_pid"   # el shell de la terminal termina con la ventana cerrada
sleep 1.5
n=$(request term_list)
[[ $n == 1 ]] || fail "control: la terminada debía seguir en el host con la ventana cerrada y hay $n"
run_window slot2.log "$B"; sleep 3
n=$(request term_list)
[[ $n == 1 ]] || fail "tras reabrir el host tiene $n terminales; la terminada debía liberarse y quedar solo la nueva"
echo "OK lugar liberado al reabrir (1 -> 1, no 2)"
