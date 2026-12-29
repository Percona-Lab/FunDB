#!/usr/bin/env bash
# Replicates between MySQL and FunDB in both directions. In each round sysbench
# writes to one side while FunDB servers are killed, then the writes move to the
# other side. Each round also changes definitions. All data is compared after each.
#
#   scripts/with-cluster.sh scripts/two-way-failover.sh [ROUNDS] [SECONDS] [THREADS]
#
# WIPES the MySQL server, which needs gtid_mode=ON. Settings: MYSQL_HOST
# MYSQL_PORT (127.0.0.1:3307, root without a password), FUNDB_HOST (where MySQL
# reaches FunDB, 127.0.0.1), FUNDB (bin/fundb), ROWS (20000), BASE (4406, the
# first of four ports for FunDB), IMAGE (FULL, FunDB's binlog_row_image),
# KEEP (a directory for logs and data if something differs)
set -euo pipefail
cd "$(dirname "$0")/.."
rounds=${1:-4} secs=${2:-15} threads=${3:-8}
host=${MYSQL_HOST:-127.0.0.1} port=${MYSQL_PORT:-3307} here=${FUNDB_HOST:-127.0.0.1}
fundb=${FUNDB:-bin/fundb} rows=${ROWS:-20000} db=twoway base=${BASE:-4406}
last=$((base + 3)) servers="$base $((base + 1)) $((base + 2))"
dir=$(mktemp -d)
my() { mysql -h"$host" -P"$port" -uroot -N -B "$@"; }
fun() { mysql -h127.0.0.1 -P"$last" -uroot -N -B "$@"; } # this one stays alive
declare -A pids
start() { "$fundb" -listen "$here:$1" -keyspace twoway >> "$dir/$1.log" 2>&1 & pids[$1]=$!; disown; }
trap 'kill -9 "${pids[@]}" 2> /dev/null; rm -rf "$dir"' EXIT
for p in $last $servers; do start $p; sleep 0.5; done
load() { # port, sysbench's command
  sysbench oltp_write_only --mysql-host="$([ "$1" = "$last" ] && echo 127.0.0.1 || echo "$host")" --mysql-port="$1" --mysql-user=root --mysql-db=$db --mysql-ignore-errors=1213,1205 \
    --tables=4 --table-size="$rows" --threads="$threads" "${@:2}"
}
columns() { "$1" -e "SHOW REPLICA STATUS" | cut -f"$2"; }
failed() {
  echo "$1"
  mysql -h127.0.0.1 -P"$last" -uroot -E -e "SHOW REPLICA STATUS" | grep -E "Running|Error|Gtid" || true
  mysql -h"$host" -P"$port" -uroot -E -e "SHOW REPLICA STATUS; SELECT last_error_message FROM performance_schema.replication_applier_status_by_worker" | grep -E "Running|rror|Gtid" | grep -v ": *$" || true
  exit 1
}
follow() { # from, to: the second one gets everything that the first one has
  local end begin
  end=$($1 -e "SELECT @@global.gtid_executed" | tr -d '\\n') begin=$SECONDS
  until [ "$($2 -e "SELECT GTID_SUBSET('$end', @@global.gtid_executed)")" = 1 ]; do
    ((SECONDS - begin < 60)) || failed "$2 has not caught up with $end"
    sleep 0.05
  done
}
same() {
  local t q
  for t in $(my -e "SELECT table_name FROM information_schema.tables WHERE table_schema='$db' ORDER BY 1"); do
    q="SELECT * FROM $db.$t ORDER BY id"
    my -e "$q" > "$dir/a"; fun -e "$q" > "$dir/b"
    cmp -s "$dir/a" "$dir/b" || { diff "$dir/a" "$dir/b" | cut -c1-150 | head -20 || true; [ -z "${KEEP:-}" ] || cp -r "$dir" "$KEEP"; failed "$t differs"; }
  done
  [ "$(my -e "SHOW TABLES IN $db")" = "$(fun -e "SHOW TABLES IN $db")" ] || failed "the tables are not the same"
}

my -e "STOP REPLICA; RESET REPLICA ALL; SET GLOBAL super_read_only=OFF; SET GLOBAL read_only=OFF; DROP DATABASE IF EXISTS $db; RESET BINARY LOGS AND GTIDS;
  CREATE USER IF NOT EXISTS repl IDENTIFIED BY 'repl-secret'; GRANT REPLICATION SLAVE, REPLICATION CLIENT ON *.* TO repl; CREATE DATABASE $db;
  CREATE TABLE $db.ten (id INT PRIMARY KEY); INSERT INTO $db.ten VALUES (0),(1),(2),(3),(4),(5),(6),(7),(8),(9)"
load "$port" prepare > /dev/null
fun -e "CREATE USER repl IDENTIFIED BY 'repl-secret'; GRANT REPLICATION SLAVE, REPLICATION CLIENT ON *.* TO repl; SET GLOBAL fundb_binlog = ON; SET GLOBAL binlog_row_image = ${IMAGE:-FULL};
  CHANGE REPLICATION SOURCE TO SOURCE_HOST='$host', SOURCE_PORT=$port, SOURCE_USER='repl', SOURCE_PASSWORD='repl-secret', SOURCE_CONNECT_RETRY=1, SOURCE_AUTO_POSITION=1; START REPLICA" 2>&1 | grep -v Warning || true
follow my fun
my -e "CHANGE REPLICATION SOURCE TO SOURCE_HOST='$here', SOURCE_PORT=$base, SOURCE_USER='repl', SOURCE_PASSWORD='repl-secret', SOURCE_AUTO_POSITION=1, SOURCE_SSL=0,
    GET_SOURCE_PUBLIC_KEY=1, SOURCE_CONNECT_RETRY=1, SOURCE_RETRY_COUNT=1, SOURCE_HEARTBEAT_PERIOD=1, SOURCE_CONNECTION_AUTO_FAILOVER=1"
for p in $servers; do my -e "DO asynchronous_connection_failover_delete_source('', '$here', $p, '')" 2> /dev/null || true
  my -e "DO asynchronous_connection_failover_add_source('', '$here', $p, '', 50)"; done
# MySQL has all that FunDB had before its log began, and has to know that.
my -e "SET GLOBAL gtid_purged='+$(fun -e "SELECT GTID_SUBTRACT(@@global.gtid_purged, '$(my -e 'SELECT @@global.gtid_executed' | tr -d '\\n')')" | tr -d '\\n')'"
my -e "START REPLICA"
follow fun my
same
echo "both replicate from each other"
kills=0
for ((r = 1; r <= rounds; r++)); do
  if ((r % 2)); then writes=my other=fun at=$port; else writes=fun other=my at=$last; fi
  load "$at" --time="$secs" run > "$dir/sysbench" &
  load=$!
  $writes $db -e "CREATE TABLE r$r (id INT PRIMARY KEY, v INT); INSERT INTO r$r VALUES (1,1),(2,2); ALTER TABLE r$r ADD COLUMN w INT NOT NULL DEFAULT 7, ADD KEY (v);
    UPDATE r$r SET w=8 WHERE id=1; CREATE TABLE copy$r (id INT PRIMARY KEY) SELECT id FROM r$r; CREATE TABLE gone (id INT PRIMARY KEY); INSERT INTO gone VALUES (1); DROP TABLE gone"
  # A transaction that FunDB applies in parts, as it is larger than 3 MB
  $writes $db -e "CREATE TABLE big$r (id INT PRIMARY KEY, n INT NOT NULL, pad CHAR(200) NOT NULL);
    INSERT INTO big$r SELECT a.id+10*b.id+100*c.id+1000*d.id+10000*e.id, 0, REPEAT('x',200) FROM ten a, ten b, ten c, ten d, ten e WHERE d.id+10*e.id < 16"
  if [ $writes = my ]; then my $db -e "UPDATE big$r SET n=n+1; UPDATE big$r SET n=n+1; DELETE FROM big$r WHERE id%2=0"; fi
  if ((r > 1)); then $writes $db -e "INSERT INTO r$((r - 1)) VALUES (3,3,3); ALTER TABLE r$((r - 1)) DROP COLUMN w, RENAME TO old$((r - 1)); TRUNCATE copy$((r - 1))"; fi
  n=0
  while kill -0 $load 2> /dev/null; do
    sleep 2
    # In turn the server that MySQL reads from and the one that applies MySQL's changes
    p=$(columns my 4)
    if ((n++ % 2)); then
      a=$(grep -l "replicating" "$dir"/*.log | xargs ls -t | head -1); a=$(basename "$a" .log)
      [ "$a" = "$last" ] || p=$a
    fi
    kill -9 "${pids[$p]}"; kills=$((kills + 1))
    sleep 1; start "$p"
  done
  begin=$(date +%s.%N)
  follow $writes $other
  took=$(echo "$(date +%s.%N) - $begin" | bc)
  follow $other $writes
  same
  echo "round $r, writes to $([ $writes = my ] && echo MySQL || echo FunDB):$(grep "transactions:" "$dir/sysbench" | tr -s ' '), the other side was complete after $took s, all tables are equal"
done
for x in my fun; do
  # The last server that was killed may be the one that connects to MySQL.
  for ((i = 0; i < 100; i++)); do columns $x 11,12 | grep -q "Yes.Yes" && break; sleep 0.1; done
  ((i < 100)) || failed "$x does not replicate any more"
done
# Nothing may be missing when old logs are gone.
fun -e "PURGE BINARY LOGS BEFORE NOW()"
my -e "STOP REPLICA; START REPLICA"; sleep 2
[ "$(columns my 11,12)" = Yes$'\t'Yes ] || failed "MySQL cannot go on"
follow fun my
echo "$kills servers were killed; after a purge MySQL still goes on"
my -e "STOP REPLICA; RESET REPLICA ALL"
grep -h "panic\|ERROR" "$dir"/*.log || true
