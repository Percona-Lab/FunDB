#!/usr/bin/env bash
# Compares statements about places on FunDB, MySQL 9.7 and MariaDB 12.3 on this machine, one
# server at a time, and puts what bench/spatial prints into OUT, one file per server and round.
#
#   bench/spatial/compare.sh            # the cluster is made in CLUSTER
#
# The other two run in containers without a network of their own. All changed settings of
# the servers are below: caches that hold all data, and each commit safe on disk.
set -euo pipefail
cd "$(dirname "$0")/../.."
trap '[ -z "${FUNDB:-}" ] || kill "$FUNDB" 2> /dev/null' EXIT
OUT=${OUT:-/tmp/spatial} CLUSTER=${CLUSTER:-/root/bench-cluster} ROUNDS=${ROUNDS:-2} SYSTEMS=${SYSTEMS:-fundb mysql mariadb}
PORT=${PORT:-3399}
mkdir -p "$OUT" bin
go build -o bin/spatial ./bench/spatial

start() {
  case $1 in
  fundb)
    scripts/cluster.sh start "$CLUSTER" > /dev/null
    bin/fundb -listen "127.0.0.1:$PORT" -cluster-file "$CLUSTER/fdb.cluster" -fdb-client-threads 4 \
      -fdb-client-library "$PWD/build/fdb/dist/lib/libfdb_c.so" 2>> "$OUT/fundb.log" &
    FUNDB=$! ;;
  *)
    docker start "spatial-$1" > /dev/null 2>&1 || case $1 in
    mysql)
      docker run -d --name spatial-mysql --network host -e MYSQL_ALLOW_EMPTY_PASSWORD=1 mysql:9.7 --port="$PORT" --mysqlx=OFF \
        --bind-address=127.0.0.1 --innodb-buffer-pool-size=16G --innodb-redo-log-capacity=8G --tls-version= ;;
    mariadb)
      docker run -d --name spatial-mariadb --network host -e MARIADB_ALLOW_EMPTY_ROOT_PASSWORD=1 mariadb:12.3 --port="$PORT" \
        --bind-address=127.0.0.1 --innodb-buffer-pool-size=16G --innodb-log-file-size=8G --log-bin --sync-binlog=1 --skip-ssl ;;
    esac > /dev/null ;;
  esac
  for _ in $(seq 120); do
    sleep 1
    mysql -h127.0.0.1 -P"$PORT" -uroot -e "CREATE DATABASE IF NOT EXISTS places" > /dev/null 2>&1 && break
  done
  sleep 5 # the images start the server twice
  mysql -h127.0.0.1 -P"$PORT" -uroot -e "USE places" > /dev/null
}
stop() {
  if [ "$1" = fundb ]; then
    kill "$FUNDB"; wait "$FUNDB" || true; scripts/cluster.sh stop "$CLUSTER"
  else
    docker stop -t 120 "spatial-$1" > /dev/null
  fi
  sleep 3
}
for ((r = 1; r <= ROUNDS; r++)); do
  for s in $SYSTEMS; do
    start "$s"
    load=true; [ "$r" = 1 ] || load=false
    [ "$load" = true ] || bin/spatial -dsn "root@tcp(127.0.0.1:$PORT)/places" -load=false -threads 16 -seconds 3 > /dev/null # warm up
    bin/spatial -dsn "root@tcp(127.0.0.1:$PORT)/places" -load=$load "$@" | tee "$OUT/$s.$r.txt"
    stop "$s"
  done
done
