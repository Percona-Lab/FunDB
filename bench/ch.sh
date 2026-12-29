#!/usr/bin/env bash
# CH-benCHmark with go-tpc: TPC-C's transactions and analytical queries on the
# same tables at the same time.
#
#   bench/ch.sh prepare
#   bench/ch.sh run CLIENTS STREAMS [SECONDS]
#
# CLIENTS run transactions and STREAMS run the 22 queries one after the other;
# either can be 0. "run" prints tpmC, the number of queries that ended and the
# average time of each.
#
# Settings: HOST PORT USER_NAME PASSWORD DB SCALE (warehouses) GO_TPC
set -uo pipefail
HOST=${HOST:-127.0.0.1} PORT=${PORT:-3306} USER_NAME=${USER_NAME:-root} PASSWORD=${PASSWORD:-}
DB=${DB:-chbench} SCALE=${SCALE:-10} GO_TPC=${GO_TPC:-go-tpc}
go_tpc() { "$GO_TPC" "$@" -H "$HOST" -P "$PORT" -U "$USER_NAME" -p "$PASSWORD" -D "$DB" --warehouses "$SCALE"; }
sql() { MYSQL_PWD=$PASSWORD mysql --get-server-public-key -h"$HOST" -P"$PORT" -u"$USER_NAME" -N -e "$1"; }
case ${1:-} in
prepare)
  sql "DROP DATABASE IF EXISTS $DB; CREATE DATABASE $DB" && go_tpc tpcc prepare -T 8 --no-check && go_tpc ch prepare || exit 1
  for t in $(sql "SELECT table_name FROM information_schema.tables WHERE table_schema='$DB' AND table_type='BASE TABLE'"); do sql "ANALYZE TABLE $DB.$t"; done ;;
run)
  if [ "$3" = 0 ]; then go_tpc tpcc run -T "$2" --time "${4:-60}s" --ignore-error
  else go_tpc ch run -T "$2" -t "$3" --time "${4:-60}s" --ignore-error; fi ;;
*) sed -n '2,13p' "$0"; exit 2 ;;
esac
