#!/usr/bin/env bash
# Compare FoundationDB storage engines under FunDB, each on a new cluster:
#   engines.sh load     create the clusters DIR/ENGINE and load both data sets
#   engines.sh run      ROUNDS rounds, in alternating order
# Appends tab-separated lines to OUT:
#   round engine test threads tps qps avg_ms p99_ms retries cpu% read_MB written_MB
# and for loads: load engine data seconds disk_GB read_MB written_MB
# cpu% and I/O are the whole machine's, sysbench included.
#
# "small" (1 table of 1M rows) and TPC-C fit into FoundationDB's cache of 2 GB
# per storage process, "big" (BIG_TABLES tables of BIG_SIZE rows) does not.
set -euo pipefail
cd "$(dirname "$0")/.."
DIR=${DIR:?directory for the clusters} OUT=${OUT:-engines.tsv}
ENGINES=${ENGINES:-ssd-2 ssd-redwood-1} ROUNDS=${ROUNDS:-2} SECS=${SECS:-30}
BIG_TABLES=${BIG_TABLES:-16} BIG_SIZE=${BIG_SIZE:-3000000}
DISK=${DISK:-$(lsblk -no pkname "$(df --output=source "$(dirname "$DIR")" | tail -1)")}

start() {
  mkdir -p "$DIR"
  FDB_ENGINE=$1 scripts/cluster.sh start "$DIR/$1" > /dev/null
  build/fdb/dist/bin/fdbcli -C "$DIR/$1/fdb.cluster" --exec status | grep "Storage engine"
  bin/fundb -cluster-file "$DIR/$1/fdb.cluster" -fdb-client-threads 4 \
    -fdb-client-library "$PWD/build/fdb/dist/lib/libfdb_c.so" 2>> fundb.log &
  FUNDB=$!
  # After a restart, storage processes first catch up with the log.
  until sleep 5; build/fdb/dist/bin/fdbcli -C "$DIR/$1/fdb.cluster" --exec "status json" | python3 -c '
import json, sys
lags = [r["data_lag"]["seconds"] for p in json.load(sys.stdin)["cluster"]["processes"].values()
        for r in p["roles"] if r["role"] == "storage"]
sys.exit(not lags or max(lags) > 2)' 2> /dev/null; do :; done
}
stop() { kill "$FUNDB"; wait "$FUNDB" || true; scripts/cluster.sh stop "$DIR/$1"; sleep 5; }
small() { DB=sbtest TABLES=1 SIZE=1000000 bench/sysbench.sh "$@"; }
big() { DB=big TABLES=$BIG_TABLES SIZE=$BIG_SIZE bench/sysbench.sh "$@"; }
counters() { # cpu total, cpu idle, sectors read, sectors written
  awk '/^cpu / {t=0; for (i=2; i<=9; i++) t+=$i; print t, $5+$6}' /proc/stat | tr '\n' ' '
  awk -v d="$DISK" '$3==d {print $6, $10}' /proc/diskstats
}
load() { # engine data command...
  local e=$1 d=$2 a b s; shift 2
  a=$(counters); s=$SECONDS
  "$@" > /dev/null
  s=$((SECONDS - s)); sleep 10; b=$(counters) # let storage processes catch up
  awk -v k="load $e $d $s $(du -s -BM "$DIR/$e/data" | cut -dM -f1)" -v c="$a $b" 'BEGIN {split(k,x," "); split(c,y," ")
    printf "%s\t%s\t%s\t%d\t%.1f\t%.0f\t%.0f\n", x[1],x[2],x[3],x[4],x[5]/1024,(y[7]-y[3])/2048,(y[8]-y[4])/2048}' | tee -a "$OUT"
}
measure() { # round engine name threads command...
  local key="$1 $2 $3 $4" a b out; shift 4
  a=$(counters); out=$("$@"); b=$(counters)
  awk -v key="$key" -v c="$a $b" '
    /transactions:/ {gsub(/[(]/,""); t=$3} /queries:/ {gsub(/[(]/,""); q=$3}
    /avg:/ {l=$2} /99th percentile:/ {p=$3} /ignored errors:/ {e=$3}
    END {split(c,y," "); gsub(/ /,"\t",key)
      printf "%s\t%.0f\t%.0f\t%s\t%s\t%d\t%.0f\t%.0f\t%.0f\n", key, t, q, l, p, e,
        100*(1-(y[6]-y[2])/(y[5]-y[1])), (y[7]-y[3])/2048, (y[8]-y[4])/2048}' <<< "$out" | tee -a "$OUT"
}
case ${1:-} in
load)
  for e in $ENGINES; do
    start "$e"
    load "$e" small small prepare
    load "$e" tpcc bench/tpcc.sh prepare
    load "$e" big big prepare
    stop "$e"
  done ;;
run)
  for r in $(seq "$ROUNDS"); do
    order=$ENGINES; [ $((r % 2)) = 1 ] || order=$(tr ' ' '\n' <<< "$ENGINES" | tac)
    for e in $order; do
      start "$e"
      small run oltp_read_only 64 15 > /dev/null # warm up
      for t in oltp_point_select oltp_read_only oltp_read_write; do
        measure "$r" "$e" "small_$t" 64 small run $t 64 "$SECS"
      done
      bench/tpcc.sh run 64 10 > /dev/null
      for n in 16 64; do measure "$r" "$e" tpcc "$n" bench/tpcc.sh run "$n" "$SECS"; done
      big run oltp_point_select 256 60 > /dev/null
      for t in oltp_point_select oltp_read_only oltp_read_write; do
        measure "$r" "$e" "big_$t" 64 big run $t 64 "$SECS"
      done
      stop "$e"
    done
  done ;;
*) sed -n '2,12p' "$0"; exit 2 ;;
esac
