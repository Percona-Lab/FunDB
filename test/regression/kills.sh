#!/usr/bin/env bash
# Run TestHistories on a cluster of several processes, one of which gets killed and
# started again all the time.
#
#   test/regression/kills.sh DIR
#
# DIR is for the cluster, and is removed. The variables of the build have to be set.
set -uo pipefail
cd "$(dirname "$0")/../.."
DIR=$(realpath -m "$1")
scripts/cluster.sh stop "$DIR" > /dev/null 2>&1; rm -rf "$DIR"
scripts/cluster.sh start "$DIR" || exit 1
go test -c -o "$DIR/test" ./test || exit 1
# There is nothing to compare with: the checker is tried elsewhere.
(cd test && env -u MYSQL_DSN -u MARIADB_DSN FDB_CLUSTER_FILE="$DIR/fdb.cluster" "$DIR/test" -test.v -test.timeout 300s -test.run TestHistories) & TEST=$!
sleep 3
kills=0
while kill -0 $TEST 2> /dev/null; do
  mapfile -t LIST < <(pgrep -f "fdbserver.*$DIR/")
  [ ${#LIST[@]} -gt 0 ] || break
  victim=${LIST[$((RANDOM % ${#LIST[@]}))]}
  mapfile -d '' COMMAND < "/proc/$victim/cmdline"
  kill -9 "$victim" && kills=$((kills + 1))
  sleep 0.2
  setsid "${COMMAND[@]}" > /dev/null 2>&1 < /dev/null &
  sleep 1.5
done
wait $TEST; status=$?
echo "$kills processes were killed"
pkill -f "fdbserver.*$DIR/"
scripts/cluster.sh stop "$DIR" > /dev/null 2>&1; rm -rf "$DIR"
exit $status
