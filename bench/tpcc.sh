#!/usr/bin/env bash
# Run TPC-C with Percona-Lab/sysbench-tpcc:
#   tpcc.sh prepare [THREADS] | run [THREADS] [SECONDS] | check [THREADS] | cleanup
# SYSBENCH_TPCC is its checkout, SCALE the number of warehouses.
set -euo pipefail
export HOST=${HOST:-127.0.0.1} PORT=${PORT:-3306} USER_NAME=${USER_NAME:-root} PASSWORD=${PASSWORD:-}
DB=${DB:-tpcc} SCALE=${SCALE:-10}
cd "${SYSBENCH_TPCC:?set it to a checkout of https://github.com/Percona-Lab/sysbench-tpcc}"
sql() { MYSQL_PWD=$PASSWORD mysql -h"$HOST" -P"$PORT" -u"$USER_NAME" -e "$1"; }
tpcc() { # threads, options and command
  local n=$1; shift
  # FunDB has no foreign keys; sysbench-tpcc works the same without them.
  ./tpcc.lua --db-driver=mysql --mysql-host="$HOST" --mysql-port="$PORT" --mysql-user="$USER_NAME" \
    --mysql-password="$PASSWORD" --mysql-db="$DB" --tables=1 --scale="$SCALE" --use_fk=0 --threads="$n" "$@"
}
# sysbench-tpcc loads 100,000 items in one transaction, and checks all warehouses
# in another. Both exceed FoundationDB's limits of 10 MB and 5 seconds. This lets
# FunDB split them. Other servers reject the setting, which is ignored here.
split() { sql "SET GLOBAL fundb_bulk_load = $1" 2> /dev/null || true; }
case ${1:-} in
prepare)
  sql "CREATE DATABASE IF NOT EXISTS $DB"
  split ON
  code=0; tpcc "${2:-$SCALE}" prepare || code=$?
  split OFF
  exit $code ;;
run) tpcc "${2:-16}" --time="${3:-60}" --report-interval=10 --percentile=99 run ;;
check)
  split ON
  out=$(tpcc "${2:-2}" check 2>&1) || true
  split OFF
  echo "$out"
  [ "$(grep -c PASSED <<< "$out")" = $((10 * SCALE)) ] && ! grep -q FAILED <<< "$out" ;;
cleanup) sql "DROP DATABASE $DB" ;;
*) sed -n '2,4s/^# //p' "$0"; exit 1 ;;
esac
