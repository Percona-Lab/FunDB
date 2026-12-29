#!/usr/bin/env bash
# Speed of an older commit and of the working tree, in turn on the same cluster.
#
#   bench/ab.sh COMMIT [DIR]
#
# Prints the median QPS of ROUNDS runs. 256 threads matter: there the machine has no
# idle CPU left, so what a statement costs shows, which 64 threads can hide.
# Settings: ROUNDS SECS THREADS TESTS SIZE CLIENT_THREADS, OLD_SQL and NEW_SQL (to
# run after preparing the data)
set -euo pipefail
cd "$(dirname "$0")/.."
old=${1:?commit} dir=${2:-/tmp/fundb-ab}
export TABLES=1 SIZE=${SIZE:-1000000}
lib=$PWD/build/fdb/dist/lib/libfdb_c.so
rm -rf "$dir"; mkdir -p "$dir/src/build"
git archive "$old" | tar x -C "$dir/src"
rm -rf "$dir/src/third_party"; ln -s "$PWD/third_party" "$dir/src/third_party"; ln -s "$PWD/build/fdb" "$dir/src/build/fdb"
(cd "$dir/src" && go build -o "$dir/fundb-old" ./cmd/fundb)
go build -o "$dir/fundb-new" ./cmd/fundb
scripts/cluster.sh start "$dir/cluster" > /dev/null
pid=
stop() { [ -z "$pid" ] || { kill "$pid"; wait "$pid" 2> /dev/null || true; }; pid=; }
trap 'stop; scripts/cluster.sh stop "$dir/cluster"' EXIT
start() {
  stop
  "$dir/fundb-$1" -cluster-file "$dir/cluster/fdb.cluster" -keyspace "ab$1" -fdb-client-threads "${CLIENT_THREADS:-4}" \
    -fdb-client-library "$lib" 2>> "$dir/fundb-$1.log" &
  pid=$!
  for _ in $(seq 30); do sleep 1; (exec 3<> "/dev/tcp/127.0.0.1/3306") 2> /dev/null && return; done
}
for v in old new; do
  start $v; bench/sysbench.sh prepare > /dev/null
  q=${v^^}_SQL; [ -z "${!q:-}" ] || mysql -h127.0.0.1 -uroot -e "${!q}"
done
sleep 15
for _ in $(seq "${ROUNDS:-3}"); do
  for v in old new; do
    start $v
    bench/sysbench.sh sweep oltp_read_only 4 64 > /dev/null # warm up
    for t in ${TESTS:-oltp_point_select oltp_read_only oltp_read_write}; do
      for n in ${THREADS:-64 256}; do
        bench/sysbench.sh sweep "$t" "${SECS:-10}" "$n" | awk -v v=$v 'NR > 1 {print $1, $2, v, $3}' >> "$dir/results"
      done
    done
  done
done
sort -k1,1 -k2,2n -k3,3r -k4,4n "$dir/results" | awk '
  function done_(m) { if (k == "") return; m = q[int((n + 1) / 2)]
    split(k, p, " "); if (p[3] == "old") old = m
    else printf "%-20s %4d threads  %8d -> %8d  %+.1f%%\n", p[1], p[2], old, m, 100 * (m / old - 1) }
  {key = $1 " " $2 " " $3; if (key != k) {done_(); k = key; n = 0; delete q} q[++n] = $4} END {done_()}'
