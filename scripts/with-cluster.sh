#!/usr/bin/env bash
# Run a command against a throwaway single-process FoundationDB cluster kept
# in a temporary directory. FDB_CLUSTER_FILE points the command at it.
# It stores up to 4 GB in memory unless FDB_ENGINE names another storage engine.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
BIN=$ROOT/build/fdb/dist/bin
DIR=$(mktemp -d)
PORT=${FDB_TEST_PORT:-14500}
export FDB_CLUSTER_FILE=$DIR/fdb.cluster
echo "test:$$x$RANDOM@127.0.0.1:$PORT" > "$FDB_CLUSTER_FILE"
mkdir "$DIR/data" "$DIR/logs"
"$BIN/fdbserver" -p "127.0.0.1:$PORT" --storage-memory 4GiB -C "$FDB_CLUSTER_FILE" -d "$DIR/data" -L "$DIR/logs" > "$DIR/server.log" 2>&1 &
PID=$!
trap 'kill $PID 2>/dev/null; wait $PID 2>/dev/null || true; rm -rf "$DIR"' EXIT
"$BIN/fdbcli" -C "$FDB_CLUSTER_FILE" --timeout 30 --exec "configure new single ${FDB_ENGINE:-memory}" > /dev/null
"$BIN/fdbcli" -C "$FDB_CLUSTER_FILE" --timeout 30 --exec "status minimal"
"$@"
