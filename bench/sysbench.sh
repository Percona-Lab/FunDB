#!/usr/bin/env bash
# Run sysbench against a FunDB server that is already listening.
#
#   bench/sysbench.sh prepare | cleanup
#   bench/sysbench.sh run TEST THREADS [SECONDS]
#   bench/sysbench.sh sweep TEST SECONDS THREADS...
#
# TEST is a sysbench OLTP test, e.g. oltp_point_select.
# Settings: HOST PORT USER_NAME PASSWORD DB TABLES SIZE DIST PS
set -euo pipefail
HOST=${HOST:-127.0.0.1} PORT=${PORT:-3306} USER_NAME=${USER_NAME:-root} PASSWORD=${PASSWORD:-}
DB=${DB:-sbtest} TABLES=${TABLES:-4} SIZE=${SIZE:-1000000} DIST=${DIST:-uniform} PS=${PS:-auto}
sb() { # test, sysbench options..., command
  local test=$1; shift
  sysbench "$test" --db-driver=mysql --mysql-host="$HOST" --mysql-port="$PORT" --mysql-user="$USER_NAME" \
    --mysql-password="$PASSWORD" --mysql-db="$DB" --tables="$TABLES" --table-size="$SIZE" \
    --rand-type="$DIST" --db-ps-mode="$PS" "$@"
}
run() { # test threads seconds
  sb "$1" --threads="$2" --time="$3" --percentile=99 --report-interval=0 run
}
case ${1:-} in
prepare)
  MYSQL_PWD=$PASSWORD mysql -h"$HOST" -P"$PORT" -u"$USER_NAME" -e "CREATE DATABASE IF NOT EXISTS $DB"
  sb oltp_point_select --threads="$TABLES" prepare ;;
cleanup) sb oltp_point_select cleanup ;;
run) run "$2" "$3" "${4:-60}" ;;
sweep)
  test=$2 secs=$3; shift 3
  printf '%-24s %8s %10s %8s %8s %8s %8s\n' test threads qps avg_ms p99_ms errors reconn
  for n in "$@"; do
    out=$(run "$test" "$n" "$secs") || { echo "$out" >&2; exit 1; }
    awk -v t="$test" -v n="$n" '
      /queries:/ {gsub(/[(]/,""); q=$3} /avg:/ {a=$2} /99th percentile:/ {p=$3}
      /ignored errors:/ {e=$3} /reconnects:/ {r=$2}
      END {printf "%-24s %8d %10.0f %8.2f %8.2f %8d %8d\n", t, n, q, a, p, e, r}' <<< "$out"
  done ;;
*) sed -n '2,10p' "$0"; exit 2 ;;
esac
