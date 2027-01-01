#!/usr/bin/env bash
# Random changes of a table while others write it, in several ways at the same time. After each
# change all rows and indexes are compared with what was written.
#
#   test/regression/changes.sh DIR
#
# DIR gets the logs, and a line for each way with its name, 1 if all was right or 0, and 1. SEED
# is a new number in each run, and CHANGES_SECONDS (1200) how long it takes. The seeds that have
# found mistakes run first, for a tenth of that.
set -uo pipefail
cd "$(dirname "$0")/../.."
ROOT=$PWD OUT=$(realpath -m "$1") SEED=${SEED:-$RANDOM} SECONDS_EACH=${CHANGES_SECONDS:-1200} PORT=${CHANGES_PORT:-16200}
KNOWN="1 11 12 13 14 1032 12441"
mkdir -p "$OUT"
say() { printf '%(%H:%M:%S)T %s\n' -1 "$*" >&2; }
say "random changes of tables, SEED=$SEED"
cd rust
BINARY=$(cargo test --release -p fundb-store --test changes --no-run 2>&1 | tee "$OUT/changes.build.log" | sed -n 's/.*Executable.*(\(.*\))$/\1/p')
[ -x "$BINARY" ] || { cat "$OUT/changes.build.log" >&2; exit 1; }
BINARY=$(realpath "$BINARY")
cd crates/store

JOBS=()
way() { # name, seed, seconds, more variables
  local name=$1 seed=$2 seconds=$3 log port=$PORT; shift 3
  PORT=$((PORT + 1)) log=$OUT/changes.${name// /-}.log
  (
    if env "$@" SEED="$seed" FUNDB_TEST_SECONDS="$seconds" FDB_TEST_PORT=$port ${CLUSTER:-"$ROOT/scripts/with-cluster.sh"} "$BINARY" --nocapture ${THREADS:+--test-threads $THREADS} > "$log" 2>&1; then
      right=1
    else
      right=0
      say "failed: changes of tables, $name; see $log. To repeat it:"
      echo "  cd rust && $* SEED=$seed FUNDB_TEST_SECONDS=$seconds ../scripts/with-cluster.sh cargo test --release -p fundb-store --test changes -- --nocapture" >&2
    fi
    printf 'changes of tables, %s\t%d\t1\n' "$name" $right >> "$OUT/changes.tsv"
  ) & JOBS+=($!)
}
: > "$OUT/changes.tsv"
for seed in $KNOWN; do way "seed $seed" "$seed" $((SECONDS_EACH / 10)); done
wait "${JOBS[@]}"; JOBS=()

# Processes of FoundationDB are killed, for one table after the other, in a cluster that has several.
DIR=$OUT/changes.cluster
scripts() { FDB_PORT=$((PORT + 50)) "$ROOT/scripts/cluster.sh" "$@"; }
rm -rf "$DIR"; scripts start "$DIR" > "$OUT/changes.cluster.log" 2>&1 || { cat "$OUT/changes.cluster.log" >&2; exit 1; }
sleep 5 # the first commits come while it still chooses its processes
way "new seed" "$SEED" "$SECONDS_EACH" A=1
way "another new seed" $((SEED + 1)) "$SECONDS_EACH" A=1
way "reads from the history" $((SEED + 2)) "$SECONDS_EACH" FUNDB_TEST_LONG=1
way "busy machine" $((SEED + 3)) "$SECONDS_EACH" FUNDB_TEST_LOAD="$(nproc)"
THREADS=1 CLUSTER=env way "killed processes" $((SEED + 4)) $((SECONDS_EACH / 2)) FDB_CLUSTER_FILE="$DIR/fdb.cluster" FUNDB_TEST_KILLS="$DIR"
wait "${JOBS[@]}"
pkill -f "fdbserver.*$DIR/"
scripts stop "$DIR" > /dev/null 2>&1; rm -rf "$DIR"
say "$(grep -h '^changes:' "$OUT"/changes.*.log | wc -l) runs of random changes ended"
! grep -q '	0	1$' "$OUT/changes.tsv"
