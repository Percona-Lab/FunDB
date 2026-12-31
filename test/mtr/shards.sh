#!/usr/bin/env bash
# Run the whole suite in parallel, each shard with servers of its own: MySQL in
# docker, FoundationDB in memory and FunDB.
#
#   test/mtr/shards.sh TESTS OUT [mtr options]
#
# TESTS is the directory that fetch.sh printed. OUT gets result.log with one
# line per test and diffs.tsv. SHARDS (one per 5 GB of memory and per core, 12 at
# most) and MODE (mysql9.7, mysql8.0 or mariadb: how FunDB behaves and which
# server it is compared with) can be set. It uses the ports 134xx, 135xx and 148xx.
set -uo pipefail
TESTS=$(realpath "$1") OUT=$(realpath -m "$2"); shift 2
cd "$(dirname "$0")/../.."
MODE=${MODE:-mysql9.7}
OPTIONS=(--skip-log-bin --innodb-flush-log-at-trx-commit=0 --innodb-doublewrite=OFF --innodb-buffer-pool-size=128M --innodb-use-native-aio=OFF)
case $MODE in
mysql9.7) IMAGE=mysql:9.7; OPTIONS+=(--mysqlx=OFF --secure-file-priv=) ;;
mysql8.0) IMAGE=mysql:8.0; OPTIONS+=(--mysqlx=OFF --secure-file-priv=) ;;
mariadb) IMAGE=mariadb:13.1 ;;
*) echo "unknown mode $MODE" >&2; exit 1 ;;
esac
FDB=$PWD/build/fdb/dist/bin
GB=$(awk '/MemTotal/ {print int($2 / 5000000)}' /proc/meminfo)
N=${SHARDS:-$(printf '%s\n' "$(nproc)" "$GB" 12 | sort -n | head -1)}
N=$((N > 0 ? N : 1))
mkdir -p "$OUT"
go build -o "$OUT/fundb" ./cmd/fundb && CGO_ENABLED=0 go build -o "$OUT/mtr" ./test/mtr || exit 1
PIDS=()
stop() {
  [ ${#PIDS[@]} = 0 ] || kill "${PIDS[@]}" 2> /dev/null
  for i in $(seq 0 $((N - 1))); do docker rm -fv "fundb-mtr-$i" > /dev/null 2>&1; rm -rf "$OUT/s$i/data"; done
}
trap stop EXIT
for i in $(seq 0 $((N - 1))); do
  D=$OUT/s$i; rm -rf "$D"; mkdir -p "$D/data" "$D/logs" "$D/run"; chmod 777 "$D/run"
  docker rm -fv "fundb-mtr-$i" > /dev/null 2>&1
  docker run -d --name "fundb-mtr-$i" --network host --tmpfs /var/lib/mysql -v "$(realpath "$D")/run:/var/run/mysqld" -e MYSQL_ALLOW_EMPTY_PASSWORD=1 -e MYSQL_ROOT_HOST=% -e MARIADB_ALLOW_EMPTY_ROOT_PASSWORD=1 "$IMAGE" \
    --port=$((13400 + i)) "${OPTIONS[@]}" > /dev/null || exit 1
  echo "m$i:m$i@127.0.0.1:$((14800 + i))" > "$D/fdb.cluster"
  "$FDB/fdbserver" -p "127.0.0.1:$((14800 + i))" -C "$D/fdb.cluster" -d "$D/data" -L "$D/logs" --memory 2GiB --cache-memory 200MiB > /dev/null 2>&1 &
  PIDS+=($!)
done
sleep 2
for i in $(seq 0 $((N - 1))); do
  "$FDB/fdbcli" -C "$OUT/s$i/fdb.cluster" --timeout 30 --exec "configure new single memory" > /dev/null || exit 1
  (ulimit -v 12000000; exec "$OUT/fundb" -listen "127.0.0.1:$((13500 + i))" -memory 3000000000 -compatibility "$MODE" -cluster-file "$OUT/s$i/fdb.cluster" > "$OUT/s$i/fundb.log" 2>&1) &
  PIDS+=($!)
done
for i in $(seq 0 $((N - 1))); do
  for _ in $(seq 60); do docker exec "fundb-mtr-$i" sh -c "\$(command -v mysqladmin || command -v mariadb-admin) -h127.0.0.1 -P$((13400 + i)) ping" > /dev/null 2>&1 && break; sleep 1; done
done
RUNS=()
for i in $(seq 0 $((N - 1))); do
  "$OUT/mtr" -fundb "root@tcp(127.0.0.1:$((13500 + i)))/" -mysql "root@unix($(realpath "$OUT")/s$i/run/mysqld.sock)/" -suite "$TESTS" -shard "$i/$N" -o "$OUT/s$i/d.tsv" "$@" > "$OUT/s$i/run.log" 2>&1 &
  RUNS+=($!)
done
wait "${RUNS[@]}"
cat "$OUT"/s*/d.tsv > "$OUT/diffs.tsv"
grep -h '^[^ ]* .* of  *[0-9]*[[:space:]]*map' "$OUT"/s*/run.log | grep -v '^[0-9]* tests, ' | sort > "$OUT/result.log"
awk '{s+=$2; r+=$4; if ($4 > 0) {t++; m+=$2/$4; if ($2==$4) f++}}
  END {printf "%d tests ran, %d without a difference; %.1f%% of the statements of a test the same on average, %.1f%% of all\n", t, f, 100*m/t, 100*s/r}' "$OUT/result.log"
