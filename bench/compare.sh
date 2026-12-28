#!/usr/bin/env bash
# Compare FunDB with Percona Server on this machine. Only one of the two runs
# at a time. Appends one tab-separated line per run to OUT:
#   round system test distribution threads tps qps avg_ms p99_ms retries cpu%
# cpu% is the whole machine's, sysbench included.
#
# SYSTEMS may also name percona-nobinlog, which turns the binary log off.
#
# TESTS=tpcc compares TPC-C instead, loaded by bench/tpcc.sh prepare.
#
# Expects both loaded by bench/sysbench.sh prepare with TABLES=1, Percona
# Server set up with bench/percona-server.cnf and a user bench/bench, and a
# FoundationDB cluster made by scripts/cluster.sh in CLUSTER.
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=${OUT:-compare.tsv} SECS=${SECS:-20} ROUNDS=${ROUNDS:-2} CLUSTER=${CLUSTER:-/root/bench-cluster}
THREADS=${THREADS:-1 16 64 256} CLIENT_THREADS=${CLIENT_THREADS:-4}
SYSTEMS=${SYSTEMS:-percona fundb} TESTS=${TESTS:-oltp_point_select oltp_read_only oltp_read_write}
NOBINLOG=/etc/mysql/conf.d/zzz-nobinlog.cnf
export TABLES=1 SIZE=${SIZE:-1000000}

start() {
  case $1 in
  percona*)
    scripts/cluster.sh stop "$CLUSTER"
    rm -f $NOBINLOG; [ "$1" = percona ] || printf '[mysqld]\nskip-log-bin\n' > $NOBINLOG
    systemctl start mysql
    export PORT=3307 USER_NAME=bench PASSWORD=bench
    # Without TLS, a first login needs the server's public key; later ones use its cache.
    mysql -h127.0.0.1 -P$PORT -u$USER_NAME -p$PASSWORD --get-server-public-key -e "SELECT 1" > /dev/null 2>&1 ;;
  fundb)
    scripts/cluster.sh start "$CLUSTER" > /dev/null
    export PORT=3306 USER_NAME=root PASSWORD=
    bin/fundb -cluster-file "$CLUSTER/fdb.cluster" -fdb-client-threads "$CLIENT_THREADS" \
      -fdb-client-library "$PWD/build/fdb/dist/lib/libfdb_c.so" 2>> fundb.log &
    FUNDB=$! ;;
  esac
  sleep 3
  if [ "$TESTS" = tpcc ]; then bench/tpcc.sh run 64 15; else
    DIST=uniform bench/sysbench.sh run oltp_read_only 64 15
  fi > /dev/null # warm up
}
stop() {
  case $1 in
  percona*) systemctl stop mysql; rm -f $NOBINLOG ;;
  fundb) kill "$FUNDB"; wait "$FUNDB" || true; scripts/cluster.sh stop "$CLUSTER" ;;
  esac
  sleep 2
}
cpu() { awk '/^cpu / {t=0; for (i=2; i<=9; i++) t+=$i; print t, $5+$6}' /proc/stat; }
measure() { # round system test distribution threads
  local a b out
  a=$(cpu)
  if [ "$3" = tpcc ]; then out=$(bench/tpcc.sh run "$5" "$SECS"); else
    out=$(DIST=$4 bench/sysbench.sh run "$3" "$5" "$SECS")
  fi
  b=$(cpu)
  awk -v key="$1 $2 $3 $4 $5" -v cpu="$a $b" '
    /transactions:/ {gsub(/[(]/,""); t=$3} /queries:/ {gsub(/[(]/,""); q=$3}
    /avg:/ {l=$2} /99th percentile:/ {p=$3} /ignored errors:/ {e=$3}
    END {split(cpu,c," "); k=key; gsub(/ /,"\t",k)
      printf "%s\t%.0f\t%.0f\t%s\t%s\t%d\t%.0f\n", k, t, q, l, p, e, 100*(1-(c[4]-c[2])/(c[3]-c[1]))}' <<< "$out" | tee -a "$OUT"
}
for r in $(seq "$ROUNDS"); do
  systems=$SYSTEMS; [ $((r % 2)) = 1 ] || systems=$(tr ' ' '\n' <<< "$SYSTEMS" | tac)
  for s in $systems; do
    start $s
    for t in $TESTS; do
      for n in $THREADS; do measure "$r" $s $t uniform "$n"; done
    done
    # sysbench's default distribution sends most queries to 1% of the rows.
    [ "$TESTS" = tpcc ] || measure "$r" $s oltp_read_write special 64
    stop $s
  done
done
