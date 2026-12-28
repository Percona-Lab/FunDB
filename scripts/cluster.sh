#!/usr/bin/env bash
# Start or stop a FoundationDB cluster on this machine, for benchmarks.
#
#   scripts/cluster.sh start DIR [storage processes] [stateless processes] [tlogs]
#   scripts/cluster.sh stop DIR
#
# One process per role class, one copy of the data (redundancy "single"), and
# the ssd-2 storage engine unless FDB_ENGINE says otherwise.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
BIN=$ROOT/build/fdb/dist/bin
DIR=$(realpath -m "$2")
if [ "$1" = stop ]; then
  [ -f "$DIR/pids" ] && xargs kill < "$DIR/pids" || true
  rm -f "$DIR/pids"
  exit
fi
[ "$1" = start ] || { sed -n '2,9p' "$0"; exit 2; }
STORAGE=${3:-4} STATELESS=${4:-4} TLOGS=${5:-1} PORT=4500
mkdir -p "$DIR/logs"
[ -f "$DIR/fdb.cluster" ] && NEW= || { NEW=1; echo "fundb:bench@127.0.0.1:$PORT" > "$DIR/fdb.cluster"; }
: > "$DIR/pids"
launch() { # class
  mkdir -p "$DIR/data/$PORT"
  setsid nohup "$BIN/fdbserver" -p "127.0.0.1:$PORT" -C "$DIR/fdb.cluster" -d "$DIR/data/$PORT" \
    -L "$DIR/logs" --class "$1" >> "$DIR/logs/$PORT.out" 2>&1 < /dev/null &
  echo $! >> "$DIR/pids"
  PORT=$((PORT + 1))
}
for _ in $(seq "$TLOGS"); do launch log; done
for _ in $(seq "$STORAGE"); do launch storage; done
for _ in $(seq "$STATELESS"); do launch stateless; done
cli() { "$BIN/fdbcli" -C "$DIR/fdb.cluster" --timeout 60 --exec "$1"; }
[ -z "$NEW" ] || cli "configure new single ${FDB_ENGINE:-ssd-2} logs=$TLOGS"
cli "status"
