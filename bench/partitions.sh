#!/usr/bin/env bash
# What partitions cost and gain, on a FunDB server that is already listening.
#
#   bench/partitions.sh layouts   # sysbench on tables with 1, 16 and 256 partitions and without
#   bench/partitions.sh months    # queries over a month, DROP PARTITION against DELETE
#
# Settings: HOST PORT USER_NAME PASSWORD, SIZE (rows), THREADS, SECS, ROUNDS. For layouts, PID of
# the server adds the processor time per query. The tables are in databases bench_*, which
# are made anew. layouts prints: test layout round qps avg_ms p99_ms server_us_per_query
set -euo pipefail
HOST=${HOST:-127.0.0.1} PORT=${PORT:-3306} USER_NAME=${USER_NAME:-root}
export MYSQL_PWD=${PASSWORD:-}
sql() { mysql -h"$HOST" -P"$PORT" -u"$USER_NAME" -N -e "$1"; }
now() { date +%s%N; }

layouts() {
  local size=${SIZE:-200000} all="none hash1 hash16 hash256 range1 range16 range256" v n i by test options before after out
  sb() {
    local db=$1 test=$2; shift 2
    sysbench "$test" --db-driver=mysql --mysql-host="$HOST" --mysql-port="$PORT" --mysql-user="$USER_NAME" --mysql-password="$MYSQL_PWD" \
      --mysql-db="$db" --tables=1 --table-size="$size" --rand-type=uniform --percentile=99 "$@"
  }
  used() { if [ -n "${PID:-}" ]; then awk '{print ($14+$15)*10000}' "/proc/$PID/stat"; else echo 0; fi; }
  for v in $all; do
    sql "DROP DATABASE IF EXISTS bench_$v; CREATE DATABASE bench_$v"
    sb "bench_$v" oltp_common prepare > /dev/null
    n=${v//[a-z]/} by=
    case $v in
    hash*) by="PARTITION BY HASH (id) PARTITIONS $n" ;;
    range*) # also for the rows that are added
      for ((i = 1; i < n; i++)); do by+="PARTITION p$i VALUES LESS THAN ($((i * (2 * size / n)))), "; done
      by="PARTITION BY RANGE (id) ($by PARTITION pm VALUES LESS THAN MAXVALUE)" ;;
    esac
    [ -z "$by" ] || sql "ALTER TABLE bench_$v.sbtest1 $by"
    sql "ANALYZE TABLE bench_$v.sbtest1" > /dev/null
  done
  for ((i = 1; i <= ${ROUNDS:-5}; i++)); do
    for test in oltp_point_select oltp_read_only oltp_update_index oltp_insert; do
      for v in $(shuf -e $all); do
        options=; [ $test != oltp_read_only ] || options="--point-selects=0 --skip-trx=on" # four ranges of 100 rows
        before=$(used)
        out=$(sb "bench_$v" $test --threads="${THREADS:-8}" --time="${SECS:-5}" $options run)
        after=$(used)
        awk -v test=$test -v v="$v" -v i=$i -v used=$((after - before)) '
          /queries:/ {gsub(/[(]/, ""); n = $2; q = $3} /avg:/ {a = $2} /99th/ {p = $3}
          END {printf "%-18s %-9s %2d %8.0f %7.2f %7.2f %7.1f\n", test, v, i, q, a, p, used / n}' <<< "$out"
      done
    done
  done
}

months() {
  local rows=${SIZE:-3000000} parts= columns i w h p t m="at >= '2024-07-01' AND at < '2024-08-01'" jobs=()
  b() { sql "USE bench_months; $1"; }
  # several FROM...: the median of seven runs, with what starting the client takes
  several() {
    local x=() begin
    for _ in 1 2 3 4 5 6 7; do begin=$(now); b "$2" > /dev/null; x+=($((($(now) - begin) / 100000))); done
    printf '%s\n' "${x[@]}" | sort -n | awk -v what="$1" '{x[NR] = $1 / 10} END {printf "%-60s %8.1f ms (%.1f to %.1f)\n", what, x[4], x[1], x[7]}'
  }
  once() { local begin; begin=$(now); b "$2" > /dev/null; printf '%-60s %8d ms\n' "$1" $((($(now) - begin) / 1000000)); }
  sql "DROP DATABASE IF EXISTS bench_months; CREATE DATABASE bench_months"
  columns="(id INT, at DATETIME NOT NULL, customer INT, amount INT, note VARCHAR(100), PRIMARY KEY (id, at), KEY (customer))"
  for i in {1..24}; do parts+="PARTITION p$i VALUES LESS THAN ('$(date -d "2024-01-01 +$i month" +%F)'), "; done
  parts="PARTITION BY RANGE COLUMNS (at) ($parts PARTITION pm VALUES LESS THAN (MAXVALUE))"
  b "CREATE TABLE parts $columns $parts; CREATE TABLE plain $columns; CREATE TABLE dated $columns; ALTER TABLE dated ADD KEY (at)"
  for w in {0..5}; do # all tables get the rows in the same order
    for ((i = w * rows / 6; i < (w + 1) * rows / 6; i += 10000)); do
      for t in parts plain dated; do
        b "SET cte_max_recursion_depth = 100000000; INSERT INTO $t WITH RECURSIVE n AS (SELECT $i i UNION ALL SELECT i + 1 FROM n WHERE i < $((i + 9999)))
          SELECT i, '2024-01-01' + INTERVAL (i * 7919 % 730) DAY + INTERVAL i % 86400 SECOND, i * 31 % 100000, i % 1000, REPEAT('x', 80) FROM n"
      done
    done &
    jobs+=($!)
  done
  wait "${jobs[@]}"
  b "ANALYZE TABLE parts, plain, dated" > /dev/null
  echo "rows: $(b "SELECT COUNT(*) FROM parts") in all, $(b "SELECT COUNT(*) FROM parts PARTITION (p7)") in the month"
  several "only the client" "SELECT 1"
  several "sum over a month: 1 of 25 partitions" "SELECT COUNT(*), SUM(amount) FROM parts WHERE $m"
  several "the same, condition that names no partition" "SELECT COUNT(*), SUM(amount) FROM parts WHERE DATE_FORMAT(at, '%Y-%m') = '2024-07'"
  several "the same, no partitions" "SELECT COUNT(*), SUM(amount) FROM plain WHERE $m"
  several "the same, no partitions, but an index on the date" "SELECT COUNT(*), SUM(amount) FROM dated WHERE $m"
  several "whole table, partitions" "SELECT COUNT(DISTINCT customer), SUM(amount) FROM parts"
  several "whole table, no partitions" "SELECT COUNT(DISTINCT customer), SUM(amount) FROM plain"
  several "one customer by the index, 25 partitions" "SELECT SUM(amount) FROM parts WHERE customer = 500"
  several "one customer by the index, no partitions" "SELECT SUM(amount) FROM plain WHERE customer = 500"
  several "one customer in the month, 1 partition" "SELECT SUM(amount) FROM parts WHERE customer = 500 AND $m"
  several "last 10 by customer, 25 partitions merged" "SELECT * FROM parts ORDER BY customer DESC LIMIT 10"
  several "last 10 by customer, no partitions" "SELECT * FROM plain ORDER BY customer DESC LIMIT 10"
  b "CREATE TABLE x LIKE parts; ALTER TABLE x REMOVE PARTITIONING"
  for p in 1 2 3 4 5; do once "DROP PARTITION of a month" "ALTER TABLE parts DROP PARTITION p$p"; done
  for p in 6 8 9; do once "TRUNCATE PARTITION of a month" "ALTER TABLE parts TRUNCATE PARTITION p$p"; done
  once "EXCHANGE PARTITION of a month with an empty table" "ALTER TABLE parts EXCHANGE PARTITION p10 WITH TABLE x"
  once "and back, which checks the rows" "ALTER TABLE parts EXCHANGE PARTITION p10 WITH TABLE x"
  once "out again" "ALTER TABLE parts EXCHANGE PARTITION p10 WITH TABLE x"
  once "and back WITHOUT VALIDATION" "ALTER TABLE parts EXCHANGE PARTITION p10 WITH TABLE x WITHOUT VALIDATION"
  once "REORGANIZE PARTITION: a month in two" "ALTER TABLE parts REORGANIZE PARTITION p11 INTO (PARTITION p11a VALUES LESS THAN ('2024-11-15'), PARTITION p11 VALUES LESS THAN ('2024-12-01'))"
  local begin n=0 gone=1
  begin=$(now)
  while [ "$gone" -gt 0 ]; do gone=$(b "DELETE FROM dated WHERE at < '2024-02-01' LIMIT 10000; SELECT ROW_COUNT()"); n=$((n + gone)); done
  printf '%-60s %8d ms\n' "DELETE of a month, $n rows, 10000 at once" $((($(now) - begin) / 1000000))
  once "PARTITION BY for the whole table" "ALTER TABLE plain $parts"
}

case ${1:-} in
layouts | months) "$1" ;;
*) sed -n '2,11p' "$0"; exit 2 ;;
esac
