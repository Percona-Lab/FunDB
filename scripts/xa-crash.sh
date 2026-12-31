#!/usr/bin/env bash
# Kills FunDB servers, processes of FoundationDB and the coordinator of XA transactions at
# random, again and again while money is transferred between databases, and checks at the
# end that every transfer is complete or did not happen.
#
#   scripts/xa-crash.sh [SECONDS] [WORKERS]
#
# There are two banks with two FunDB servers each, on one FoundationDB cluster that keeps
# two copies in five processes. MYSQL_BANK, the DSN of a MySQL server with an empty
# database such as root@tcp(127.0.0.1:3307)/bank, is a third one, which nobody kills.
# Settings: PORT is the first of 20 free ones (4600), FUNDB (bin/fundb), XATRANSFER
# (bin/xatransfer, from go build -o bin/xatransfer ./test/coordinator/xatransfer),
# LOCK_MODE (LOCAL, OPTIMISTIC or PESSIMISTIC), KEEP=1 to keep the logs, ERRORS=n to list
# the most frequent errors of transfers.
set -euo pipefail
cd "$(dirname "$0")/.."
secs=${1:-60} workers=${2:-8} port=${PORT:-4600} mode=${LOCK_MODE:-LOCAL}
fundb=${FUNDB:-bin/fundb} transfer=${XATRANSFER:-bin/xatransfer} bin=build/fdb/dist/bin
dir=$(mktemp -d)
declare -A pids kills=([fundb]=0 [fdbserver]=0 [coordinator]=0)
trap 'kill -9 "${pids[@]}" 2> /dev/null; [ -n "${KEEP:-}" ] || rm -rf "$dir"' EXIT
end() { # name: of a process that has to be there
  kill -9 "${pids[$1$2]}" || { echo "$1$2 has ended by itself"; tail -5 "$dir/$1$2.log" "$dir/errors" 2> /dev/null; exit 1; }
  while kill -0 "${pids[$1$2]}" 2> /dev/null; do sleep 0.1; done # until its port is free
  kills[$1]=$((kills[$1] + 1))
}
fdb="$dir/fdb.cluster"
echo "xa:crash@127.0.0.1:$port,127.0.0.1:$((port + 1)),127.0.0.1:$((port + 2))" > "$fdb"
store() { # number
  mkdir -p "$dir/data$1"
  "$bin/fdbserver" -p "127.0.0.1:$((port + $1))" -C "$fdb" -d "$dir/data$1" -L "$dir" --locality-zoneid "z$1" --locality-machineid "z$1" >> "$dir/fdb.out" 2>&1 &
  pids[fdbserver$1]=$!; disown
}
serve() { # number
  "$fundb" -listen "127.0.0.1:$((port + 10 + $1))" -peer-listen "127.0.0.1:$((port + 15 + $1))" -cluster-file "$fdb" -keyspace "bank$(($1 / 2))" >> "$dir/fundb$1.log" 2>&1 &
  pids[fundb$1]=$!; disown
}
for i in 0 1 2 3 4; do store $i; done
sleep 1
"$bin/fdbcli" -C "$fdb" --timeout 60 --exec "configure new double ssd-redwood-1" > /dev/null
serve 0; serve 2; sleep 3; serve 1; serve 3; sleep 2
sql() { mysql -h127.0.0.1 -P"$((port + 10 + $1))" -uroot -N -B -e "$2"; }
for i in 0 2; do sql $i "SET GLOBAL fundb_lock_mode = $mode; CREATE DATABASE bank"; done
at() { echo "root@tcp(127.0.0.1:$((port + 10 + $1)))/bank?timeout=5s&readTimeout=30s"; }
banks="$(at 0),$(at 1);$(at 2),$(at 3)${MYSQL_BANK:+;$MYSQL_BANK}"
"$transfer" -banks "$banks" -log "$dir/decisions" -create -seconds 1 -workers "$workers" 2>> "$dir/errors"
coordinate() {
  "$transfer" -banks "$banks" -log "$dir/decisions" -seconds 100000 -workers "$workers" >> "$dir/out" 2>> "$dir/errors" &
  pids[coordinator]=$!; disown
}
coordinate
end=$((SECONDS + secs))
while ((SECONDS < end)); do
  sleep "$((RANDOM % 3)).$((RANDOM % 10))"
  case $((RANDOM % 5)) in
    0 | 1) i=$((RANDOM % 4)); end fundb $i; sleep 0.$((RANDOM % 10)); serve $i ;;
    2 | 3) i=$((RANDOM % 5)); end fdbserver $i; sleep "$((RANDOM % 4))"; store $i ;;
    4) end coordinator ""; coordinate ;;
  esac
done
kill -9 "${pids[coordinator]}"; unset 'pids[coordinator]'
sleep 5
echo "killed: ${kills[fundb]} FunDB servers, ${kills[fdbserver]} processes of FoundationDB, ${kills[coordinator]} coordinators"
echo "transfers that were decided: $(wc -l < "$dir/decisions")"
for i in 0 2; do echo "prepared in bank $((i / 2)): $(sql $i "XA RECOVER" | wc -l)"; done
"$transfer" -banks "$banks" -log "$dir/decisions" -check
for i in 0 2; do [ "$(sql $i "XA RECOVER" | wc -l)" = 0 ] || { echo "something is left in bank $((i / 2))"; exit 1; }; done
grep -h "panic\|DATA RACE" "$dir"/fundb*.log && exit 1
sort "$dir/errors" | sed 's/[0-9a-f]\{12,\}/N/g; s/[0-9]\+/N/g' | sort | uniq -c | sort -rn | head -"${ERRORS:-0}"
exit 0
