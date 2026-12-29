#!/usr/bin/env bash
# Run every benchmark on small data against a FunDB server that is listening, to
# see that all of them work. It takes about four minutes.
#
#   bench/small.sh [sysbench] [tpcc] [gotpcc] [h] [ch] [ssb] [ds]
#     
#
# HOST PORT USER_NAME PASSWORD say where FunDB is and MYSQL_DSN, if set, names a
# MySQL server whose answers to the analytical queries have to be the same, e.g.
# "root@tcp(127.0.0.1:3307)/". It gets databases of its own: small_h, small_hn,
# small_ch, small_ssb and small_ds. TPCDS is where bench/tpcds.sh puts its files.
# SYSBENCH_TPCC is a checkout of sysbench-tpcc; go-tpc has to be in PATH or in
# GO_TPC. SECS is the time per test (3).
set -uo pipefail
cd "$(dirname "$0")/.."
export HOST=${HOST:-127.0.0.1} PORT=${PORT:-3306} USER_NAME=${USER_NAME:-root} PASSWORD=${PASSWORD:-}
SECS=${SECS:-3} GO_TPC=${GO_TPC:-go-tpc} LOG=$(mktemp -d) bad=0
sql() { MYSQL_PWD=$PASSWORD mysql -h"$HOST" -P"$PORT" -u"$USER_NAME" -N -e "$1"; }
report() { # name, exit code, what to show
  if [ "$2" = 0 ]; then printf '%-34s ok    %s\n' "$1" "$3"; else printf '%-34s FAILED, see %s\n' "$1" "$LOG"; bad=1; fi
}
sysbench_all() {
  export DB=small_sb TABLES=2 SIZE=1000 DIST=uniform
  bench/sysbench.sh cleanup > /dev/null 2>&1
  bench/sysbench.sh prepare > "$LOG/sb" 2>&1; report "sysbench prepare" $? "2 tables of 1,000 rows"
  for ps in auto disable; do
    for t in point_select read_only read_write write_only insert delete update_index update_non_index; do
      out=$(PS=$ps bench/sysbench.sh run oltp_$t 8 "$SECS" 2>&1); code=$?
      echo "$out" >> "$LOG/sb"
      report "sysbench oltp_$t, ps=$ps" $code "$(awk '/queries:/ {gsub(/[(]/,""); print $3 " QPS"}' <<< "$out")"
    done
  done
  for t in select_random_points select_random_ranges; do
    out=$(bench/sysbench.sh run $t 8 "$SECS" 2>&1); code=$?
    echo "$out" >> "$LOG/sb"
    report "sysbench $t" $code "$(awk '/queries:/ {gsub(/[(]/,""); print $3 " QPS"}' <<< "$out")"
  done
}
tpcc_all() {
  export DB=small_tpcc SCALE=1
  sql "DROP DATABASE IF EXISTS small_tpcc"
  bench/tpcc.sh prepare 2 > "$LOG/tpcc" 2>&1; report "sysbench-tpcc prepare" $? "1 warehouse"
  out=$(bench/tpcc.sh run 8 $((SECS * 3)) 2>&1); code=$?; echo "$out" >> "$LOG/tpcc"
  report "sysbench-tpcc run" $code "$(awk '/transactions:/ {gsub(/[(]/,""); print $3 " TPS"}' <<< "$out")"
  bench/tpcc.sh check 2 >> "$LOG/tpcc" 2>&1; report "sysbench-tpcc check" $? "consistent"
}
gotpc() { "$GO_TPC" "$@" -H "$HOST" -P "$PORT" -U "$USER_NAME" -p "$PASSWORD" -D small_ch; }
gotpcc_all() {
  sql "DROP DATABASE IF EXISTS small_ch; CREATE DATABASE small_ch"
  gotpc tpcc prepare --warehouses 1 -T 4 > "$LOG/gotpcc" 2>&1; report "go-tpc tpcc prepare" $? "1 warehouse"
  out=$(gotpc tpcc run --warehouses 1 -T 8 --time $((SECS * 3))s 2>&1); code=$?; echo "$out" >> "$LOG/gotpcc"
  report "go-tpc tpcc run" $code "$(grep -o 'tpmC: [0-9.]*' <<< "$out" | tail -1)"
  gotpc tpcc check --warehouses 1 >> "$LOG/gotpcc" 2>&1; report "go-tpc tpcc check" $? "consistent"
}
queries() { # name, options
  local name=$1; shift
  ./bin/queries -fundb "$USER_NAME:$PASSWORD@tcp($HOST:$PORT)/" -mysql "${MYSQL_DSN:-}" "$@" > "$LOG/$name" 2>&1
  local code=$?
  grep -E '^(h|c|q|ds)[0-9]|^total' "$LOG/$name"
  report "$name" $code "$(grep -c same "$LOG/$name") results as in MySQL"
}
h_all() {
  CGO_ENABLED=0 go build -o bin/queries ./bench/queries || exit 1
  queries "TPC-H queries, indexes" -db small_h -load -scale "${SCALE_H:-0.01}"
  queries "TPC-H queries, primary keys only" -db small_hn -load -scale "${SCALE_H:-0.01}" -indexes=false
}
ch_all() {
  CGO_ENABLED=0 go build -o bin/queries ./bench/queries || exit 1
  gotpc ch prepare > "$LOG/ch" 2>&1; report "go-tpc ch prepare" $? "1 warehouse"
  queries "CH-benCHmark queries" -db small_ch -suite ch ${MYSQL_DSN:+-copy}
}
ssb_all() {
  CGO_ENABLED=0 go build -o bin/queries ./bench/queries || exit 1
  queries "Star Schema Benchmark" -suite ssb -db small_ssb -load -scale "${SCALE_H:-0.01}"
}
ds_all() {
  CGO_ENABLED=0 go build -o bin/queries ./bench/queries || exit 1
  local dir=${TPCDS:-$PWD/build/tpcds}
  [ -e "$dir/schema.sql" ] || bench/tpcds.sh "$dir" > "$LOG/fetch" 2>&1 || { report "TPC-DS files" 1; return; }
  queries "TPC-DS queries" -suite ds -dir "$dir" -db small_ds -load -limit 10s -n "${TIMES:-1}"
}
[ $# -gt 0 ] || set -- sysbench tpcc gotpcc h ch ssb ds
for what in "$@"; do ${what}_all; done
[ $bad = 0 ] && rm -rf "$LOG"
exit $bad
