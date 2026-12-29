#!/usr/bin/env bash
# Kills the FunDB server that a MySQL replica reads the binary log from, again and
# again while sysbench writes to FunDB, and compares all data at the end. The first
# server is killed while it copies the existing data to the log.
#
#   scripts/with-cluster.sh scripts/source-failover.sh [SECONDS] [THREADS]
#
# WIPES the MySQL server, which needs gtid_mode=ON. Settings: MYSQL_HOST
# MYSQL_PORT (127.0.0.1:3307, root without a password), FUNDB_HOST (where MySQL
# reaches FunDB, 127.0.0.1), FUNDB (bin/fundb), LUA (oltp_write_only), ROWS (100000)
set -euo pipefail
cd "$(dirname "$0")/.."
secs=${1:-40} threads=${2:-8}
host=${MYSQL_HOST:-127.0.0.1} port=${MYSQL_PORT:-3307} here=${FUNDB_HOST:-127.0.0.1}
fundb=${FUNDB:-bin/fundb} lua=${LUA:-oltp_write_only} rows=${ROWS:-100000}
dir=$(mktemp -d)
my() { mysql -h"$host" -P"$port" -uroot -N -B "$@"; }
fun() { mysql -h127.0.0.1 -P4409 -uroot -N -B "$@"; } # this one stays alive
declare -A pids
start() { "$fundb" -listen "$here:$1" -keyspace srcfailover >> "$dir/$1.log" 2>&1 & pids[$1]=$!; disown; }
trap 'kill "${pids[@]}" 2> /dev/null; rm -rf "$dir"' EXIT
start 4409; sleep 1
fun -e "CREATE DATABASE failover; CREATE USER repl IDENTIFIED BY 'repl-secret'; GRANT REPLICATION SLAVE ON *.* TO repl"
sb() { sysbench "$lua" --mysql-host=127.0.0.1 --mysql-port=4409 --mysql-user=root --mysql-db=failover --mysql-ignore-errors=1213,1205 --tables=4 --table-size="$rows" --threads="$threads" "$@"; }
sb prepare > /dev/null
for p in 4406 4407 4408; do start $p; done
sleep 1
my -e "STOP REPLICA; RESET REPLICA ALL; DROP DATABASE IF EXISTS failover; RESET BINARY LOGS AND GTIDS;
  CHANGE REPLICATION SOURCE TO SOURCE_HOST='$here', SOURCE_PORT=4406, SOURCE_USER='repl', SOURCE_PASSWORD='repl-secret', SOURCE_AUTO_POSITION=1, SOURCE_SSL=0,
    GET_SOURCE_PUBLIC_KEY=1, SOURCE_CONNECT_RETRY=1, SOURCE_RETRY_COUNT=1, SOURCE_HEARTBEAT_PERIOD=1, SOURCE_CONNECTION_AUTO_FAILOVER=1"
for p in 4406 4407 4408; do my -e "DO asynchronous_connection_failover_delete_source('', '$here', $p, ''); DO asynchronous_connection_failover_add_source('', '$here', $p, '', 50)" 2> /dev/null ||
  my -e "DO asynchronous_connection_failover_add_source('', '$here', $p, '', 50)"; done
sb --time="$secs" --rate="${RATE:-0}" run > "$dir/sysbench" &
load=$!
fun -e "SET GLOBAL fundb_binlog = COPY"
my -e "START REPLICA"
copying=$(date +%s.%N)
until c=$(grep -l "copying the existing data" "$dir"/*.log); do sleep 0.1; done
c=$(basename "$c" .log)
if [ "$c" != 4409 ]; then echo "killing the server on port $c, which copies"; kill -9 "${pids[$c]}"; sleep 1; start "$c"; fi
kills=0 copied=
while kill -0 $load 2> /dev/null; do
  sleep 4
  if [ -z "$copied" ] && [ "$(fun -e 'SELECT @@fundb_binlog')" = ON ]; then copied=1; echo "copied within $(echo "$(date +%s.%N) - $copying" | bc) seconds"; fi
  at=$(my -e "SHOW REPLICA STATUS" | cut -f4)
  [ "$(my -e "SHOW REPLICA STATUS" | cut -f11)" = Yes ] || continue
  echo "killing the server on port $at"
  kill -9 "${pids[$at]}"; kills=$((kills + 1))
  sleep 1; start "$at"
done
grep -E "transactions:|errors:" "$dir/sysbench"
begin=$(date +%s.%N)
until [ "$(fun -e 'SELECT @@fundb_binlog')" = ON ]; do sleep 0.2; done
end=$(fun -e "SELECT @@gtid_executed" | tr -d '\\n')
until [ "$(my -e "SELECT GTID_SUBSET('$end', @@global.gtid_executed)")" = 1 ]; do
  sleep 0.2
  if [ "$(my -e "SHOW REPLICA STATUS" | cut -f12)" = No ]; then echo "replication stopped"; my -e "SHOW REPLICA STATUS; SELECT last_error_message FROM performance_schema.replication_applier_status_by_worker"; exit 1; fi
  if (($(date +%s) - ${begin%.*} > 120)); then echo "not caught up: $end"; my -e "SELECT @@global.gtid_executed; SHOW REPLICA STATUS"; exit 1; fi
done
echo "caught up $(echo "$(date +%s.%N) - $begin" | bc) seconds after the load ended; $kills servers were killed"
bad=0
for t in 1 2 3 4; do
  # In parts, which FunDB can sort within its limits
  a= b=
  for ((i = 0; i < rows * 2; i += 20000)); do
    q="SELECT * FROM failover.sbtest$t WHERE id >= $i AND id < $((i + 20000)) ORDER BY id"
    a+=$(my -e "$q" | md5sum) b+=$(fun -e "$q" | md5sum)
  done
  [ "$a" = "$b" ] || { echo "sbtest$t differs"; bad=1; }
done
[ $bad = 0 ] && echo "all tables are equal"
my -e "STOP REPLICA; RESET REPLICA ALL"
grep -h "panic\|ERROR" "$dir"/44*.log || true
exit $bad
