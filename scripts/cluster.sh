#!/usr/bin/env bash
# Start or stop a FoundationDB cluster on this machine, for benchmarks.
#
#   scripts/cluster.sh start DIR [storage processes] [stateless processes] [tlogs]
#   scripts/cluster.sh stop DIR
#
# One process per role class, one copy of the data (redundancy "single"), and
# the ssd-redwood-1 storage engine unless FDB_ENGINE says otherwise.
# The processes listen on FDB_PORT (4500) and the next ones.
# STORAGE_CACHE is the cache of each storage process in GiB (FoundationDB's
# default is 2).
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
BIN=$ROOT/build/fdb/dist/bin
DIR=$(realpath -m "$2")
if [ "$1" = stop ]; then
  if [ -f "$DIR/pids" ]; then
    xargs kill < "$DIR/pids" 2> /dev/null || true
    # until they are gone, so that a start right after finds the ports free
    for _ in $(seq 100); do
      ps -o pid= -p "$(paste -sd, "$DIR/pids")" > /dev/null || break
      sleep 0.1
    done
  fi
  rm -f "$DIR/pids"
  exit
fi
[ "$1" = start ] || { sed -n '2,12p' "$0"; exit 2; }
STORAGE=${3:-4} STATELESS=${4:-4} TLOGS=${5:-1} PORT=${FDB_PORT:-4500}
mkdir -p "$DIR/logs"
cli() { "$BIN/fdbcli" -C "$DIR/fdb.cluster" --timeout 60 --exec "$1"; }
if [ -s "$DIR/pids" ] && xargs kill -0 < "$DIR/pids" 2> /dev/null; then
  cli "status" # already running
  exit
fi
if (exec 3<> "/dev/tcp/127.0.0.1/$PORT") 2> /dev/null; then
  echo "port $PORT is in use, perhaps by another cluster" >&2
  exit 1
fi
[ -f "$DIR/fdb.cluster" ] && NEW= || { NEW=1; echo "fundb:bench@127.0.0.1:$PORT" > "$DIR/fdb.cluster"; }
: > "$DIR/pids"
launch() { # class
  local more=()
  [ "$1" = storage ] && [ -n "${STORAGE_CACHE:-}" ] &&
    more=(--cache-memory "${STORAGE_CACHE}GiB" --memory "$((STORAGE_CACHE + 6))GiB")
  mkdir -p "$DIR/data/$PORT"
  setsid nohup "$BIN/fdbserver" -p "127.0.0.1:$PORT" -C "$DIR/fdb.cluster" -d "$DIR/data/$PORT" \
    -L "$DIR/logs" --class "$1" "${more[@]}" >> "$DIR/logs/$PORT.out" 2>&1 < /dev/null &
  echo $! >> "$DIR/pids"
  PORT=$((PORT + 1))
}
for _ in $(seq "$TLOGS"); do launch log; done
for _ in $(seq "$STORAGE"); do launch storage; done
for _ in $(seq "$STATELESS"); do launch stateless; done
[ -z "$NEW" ] || cli "configure new single ${FDB_ENGINE:-ssd-redwood-1} logs=$TLOGS"
cli "status"
