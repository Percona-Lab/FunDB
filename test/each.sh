#!/usr/bin/env bash
# each.sh program [regexp]: run each integration test whose name matches against a fundb program, as a
# process of its own with a FoundationDB cluster of its own. A test that crashes or hangs does not stop
# the others. "-" instead of the program runs the servers in the process of the tests.
#
# PAR    tests at the same time (3). Tests of speed and of large transactions need a machine with time
# PORT   the first port for the clusters, one for each of these (14600)
# OUT    directory for results.txt, the output of each test and what its servers log (build/each)
# TESTS  the compiled tests, if somebody has done that: go test -c -o file ./test
# LIMIT  seconds for a test (900)
set -uo pipefail
cd "$(dirname "$0")" || exit 1
[ $# -gt 0 ] || { sed -n '2,11s/^# \?//p' "$0"; exit 2; }
if [ "$1" = - ]; then unset FUNDB_SERVER; else FUNDB_SERVER=$(realpath -e "$1") || exit 1; export FUNDB_SERVER; fi
export OUT=$(realpath -m "${OUT:-../build/each}") LIMIT=${LIMIT:-900} FDB_ENGINE=${FDB_ENGINE:-memory}
export LD_LIBRARY_PATH=$(realpath -m ../build/fdb/dist/lib)${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH} # libfdb_c
rm -rf "$OUT"; mkdir -p "$OUT"
[ -n "${TESTS:-}" ] || { TESTS=$OUT/tests; go test -c -o "$TESTS" . || exit 1; }
export TESTS=$(realpath -e "$TESTS")
grep -ohE '^func Test[A-Za-z0-9]+' ./*_test.go | sed 's/func //' | grep -v '^TestMain$' | grep -E "${2:-.}" > "$OUT/left"
run() {
  local begin=$SECONDS result=ok
  FUNDB_SERVER_LOG=$OUT/$1.log ../scripts/with-cluster.sh timeout "$LIMIT" "$TESTS" -test.v -test.run "^$1\$" > "$OUT/$1" 2>&1 || result=FAIL
  grep -q '^--- SKIP' "$OUT/$1" && result=skip
  echo "$result $1 $((SECONDS - begin))s $([ $result = ok ] || grep -hE '^panic|_test.go:[0-9]+:' "$OUT/$1" | head -1 | cut -c1-200)" | tee -a "$OUT/results.txt"
}
worker() { while t=$(flock "$OUT/lock" sh -c 'head -1 "$OUT/left"; sed -i 1d "$OUT/left"') && [ -n "$t" ]; do run "$t"; done; }
for i in $(seq 0 $((${PAR:-3} - 1))); do FDB_TEST_PORT=$((${PORT:-14600} + i)) worker & done
wait
echo "$(grep -c ^ok "$OUT/results.txt") passed, $(grep -c ^FAIL "$OUT/results.txt") failed, $(grep -c ^skip "$OUT/results.txt") skipped" | tee -a "$OUT/results.txt"
