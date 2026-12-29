#!/usr/bin/env bash
# Kills the FunDB server that replicates from MySQL, again and again while
# sysbench writes to that MySQL server, and compares all data at the end.
#
#   scripts/with-cluster.sh scripts/replica-failover.sh [SECONDS] [THREADS]
#
# MySQL needs log_bin and gtid_mode=ON. Settings: MYSQL_HOST MYSQL_PORT
# (127.0.0.1:3307, root without a password), FUNDB (bin/fundb), LUA (oltp_write_only)
set -euo pipefail
cd "$(dirname "$0")/.."
secs=${1:-40} threads=${2:-8}
host=${MYSQL_HOST:-127.0.0.1} port=${MYSQL_PORT:-3307} fundb=${FUNDB:-bin/fundb} lua=${LUA:-oltp_write_only}
dir=$(mktemp -d)
my() { mysql -h"$host" -P"$port" -uroot -N -B "$@"; }
declare -A pids
start() { "$fundb" -listen "127.0.0.1:$1" -keyspace failover -secret-file "$dir/secret" >> "$dir/$1.log" 2>&1 & pids[$1]=$!; disown; }
trap 'kill "${pids[@]}" 2> /dev/null; rm -rf "$dir"' EXIT
fun() { # on any server that answers
  for p in 4406 4407 4408; do mysql -h127.0.0.1 -P$p -uroot --connect-timeout=2 -N -B "$@" 2> "$dir/err" && return; done
  cat "$dir/err" >&2; return 1
}
head -c 32 /dev/urandom > "$dir/secret"
for p in 4406 4407 4408; do start $p; done
sleep 2
my -e "DROP DATABASE IF EXISTS failover; CREATE DATABASE failover; CREATE USER IF NOT EXISTS repl IDENTIFIED BY 'repl-secret'; GRANT REPLICATION SLAVE, REPLICATION CLIENT ON *.* TO repl"
fun -e "CREATE DATABASE failover; SET GLOBAL gtid_purged='$(my -e 'SELECT @@gtid_executed' | tr -d '\\n')';
  CHANGE REPLICATION SOURCE TO SOURCE_HOST='$host', SOURCE_PORT=$port, SOURCE_USER='repl', SOURCE_PASSWORD='repl-secret', SOURCE_AUTO_POSITION=1, SOURCE_CONNECT_RETRY=1;
  CHANGE REPLICATION FILTER REPLICATE_DO_DB=(failover); START REPLICA"
sb() { sysbench "$lua" --mysql-host="$host" --mysql-port="$port" --mysql-user=root --mysql-db=failover --tables=4 --table-size=10000 --threads="$threads" "$@"; }
sb prepare > /dev/null
sb --time="$secs" --rate="${RATE:-0}" run > "$dir/sysbench" &
load=$!
kills=0
while kill -0 $load 2> /dev/null; do
  sleep 4
  at=$(fun -e "SHOW REPLICA STATUS" | grep -o '127.0.0.1:44[0-9]*' | tail -1 | cut -d: -f2)
  [ -n "$at" ] || continue
  echo "killing the server on port $at"
  kill -9 "${pids[$at]}"; kills=$((kills + 1))
  sleep 1; start "$at"
done
grep -E "transactions:|errors:" "$dir/sysbench"
end=$(my -e "SELECT @@gtid_executed" | tr -d '\\n')
begin=$(date +%s.%N)
until [ "$(fun -e "SELECT GTID_SUBSET('$end', @@global.gtid_executed)" || true)" = 1 ]; do
  sleep 0.2
  e=$(fun -e "SHOW REPLICA STATUS" | cut -f20) || true
  if [ "$(fun -e "SHOW REPLICA STATUS" | cut -f12)" = No ]; then echo "replication stopped: $e"; exit 1; fi
  if (($(date +%s) - ${begin%.*} > 120)); then echo "not caught up"; fun -e "SHOW REPLICA STATUS" ; exit 1; fi
done
echo "caught up $(echo "$(date +%s.%N) - $begin" | bc) seconds after the load ended; $kills servers were killed"
bad=0
for t in 1 2 3 4; do
  q="SELECT * FROM failover.sbtest$t ORDER BY id"
  a=$(my -e "$q" | md5sum) b=$(fun -e "$q" | md5sum)
  [ "$a" = "$b" ] || { echo "sbtest$t differs"; bad=1; }
done
[ $bad = 0 ] && echo "all tables are equal"
grep -h "panic\|ERROR" "$dir"/44*.log || true
exit $bad
