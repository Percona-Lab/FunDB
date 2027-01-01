#!/usr/bin/env bash
# Run everything that has ever been tested on FunDB and compare the results with
# what they were before (expected.tsv). It exits with 1 if anything got worse.
#
#   test/regression/run.sh [-accept] [part...]
#
#   unit         tests of single packages, with the race detector
#   integration  statements compared with MySQL, two servers, locks, protocol
#   parallel     the same with every query on several cores and the race detector
#   history      sessions at the same time and statements compared with MySQL,
#                with every read through the history that long transactions use
#   large        transactions with more than 10 MB of changes, also when the server
#                that commits one dies
#   kills        random transactions on three servers, checked for what isolation
#                levels forbid, while FoundationDB's processes get killed
#   sysbench     all OLTP tests of sysbench
#   tpcc         TPC-C with sysbench-tpcc, including its consistency checks
#   gotpcc       TPC-C with go-tpc, including its consistency checks
#   h ch ssb ds  analytical queries compared with MySQL: TPC-H, CH-benCHmark,
#                Star Schema Benchmark, TPC-DS
#   random       new random statements of all kinds compared with MySQL: queries in
#                each other, changes, definitions, views, functions, time zones, and
#                the plans of all of them; and random changes of tables while others
#                write them, about 25 minutes, which needs cargo. SEED repeats a run
#   drivers      what drivers of applications get from FunDB and from MySQL,
#                see test/drivers
#   wordpress    WordPress' own tests that use the database
#   mtr          the test suites of MySQL 9.7, MySQL 8.0 and MariaDB, each in the
#                mode for it, about 12 minutes
#
# With no parts it runs all of them. -accept makes the new results the expected
# ones. It needs docker, sysbench and a mysql client; test/regression/README.md
# has the details and the variables that can be set.
set -uo pipefail
cd "$(dirname "$0")/../.."
ROOT=$PWD
WORK=$(realpath -m "${WORK:-build/regression}") ACCEPT=
[ "${1:-}" = -accept ] && { ACCEPT=1; shift; }
[ $# -gt 0 ] || set -- unit integration history parallel large kills sysbench tpcc gotpcc h ch ssb ds random drivers wordpress mtr
FDB=$ROOT/build/fdb/dist
export CGO_CFLAGS="-I$FDB/include" CGO_LDFLAGS="-L$FDB/lib -lfdb_c -Wl,-rpath,$FDB/lib" GOFLAGS=-buildvcs=false
PORT=${PORT:-3316} MYSQL_PORT=${MYSQL_PORT:-3317} MYSQL_NAME=fundb-regression-mysql
MARIADB_PORT=${MARIADB_PORT:-3318} MARIADB_NAME=fundb-regression-mariadb
OUT=$WORK/out
rm -rf "$OUT"; mkdir -p "$OUT"
RESULTS=$OUT/results.tsv; : > "$RESULTS"
wants() { local p; for p in "${PARTS[@]}"; do [[ " $1 " = *" $p "* ]] && return 0; done; return 1; }
PARTS=("$@")
FUNDB_PID=
stop() {
  [ -z "$FUNDB_PID" ] || kill "$FUNDB_PID" 2> /dev/null
  docker rm -fv "$MYSQL_NAME" "$MARIADB_NAME" > /dev/null 2>&1
  [ -z "${CLUSTER:-}" ] || { scripts/cluster.sh stop "$CLUSTER"; sleep 1; rm -rf "$CLUSTER"; }
}
trap stop EXIT
say() { printf '%(%H:%M:%S)T %s\n' -1 "$*" >&2; }

# MySQL and MariaDB to compare with, and FunDB on a cluster of several processes.
# With PERCONA_DSN, Percona Server takes part too.
export MYSQL_DSN="root@tcp(127.0.0.1:$MYSQL_PORT)/" MARIADB_DSN="root@tcp(127.0.0.1:$MARIADB_PORT)/"
if wants "integration history parallel h ch ssb ds random drivers wordpress"; then
  docker rm -fv "$MYSQL_NAME" > /dev/null 2>&1
  docker run -d --name "$MYSQL_NAME" --network host -e MYSQL_ALLOW_EMPTY_PASSWORD=1 -e MYSQL_ROOT_HOST=% "${MYSQL_IMAGE:-mysql:9.7}" \
    --port="$MYSQL_PORT" --mysqlx=OFF --log-bin-trust-function-creators=1 --innodb-buffer-pool-size="${MYSQL_POOL:-2G}" > /dev/null || exit 1
  for _ in $(seq 60); do docker exec "$MYSQL_NAME" mysqladmin -h127.0.0.1 -P"$MYSQL_PORT" ping > /dev/null 2>&1 && break; sleep 1; done
fi
if wants "integration history parallel"; then
  docker rm -fv "$MARIADB_NAME" > /dev/null 2>&1
  docker run -d --name "$MARIADB_NAME" --network host -e MARIADB_ALLOW_EMPTY_ROOT_PASSWORD=1 -e MARIADB_ROOT_HOST=% "${MARIADB_IMAGE:-mariadb:13.1}" --port="$MARIADB_PORT" \
    --log-bin --binlog-format=ROW --server-id=2 > /dev/null || exit 1
  for _ in $(seq 60); do docker exec "$MARIADB_NAME" mariadb-admin -h127.0.0.1 -P"$MARIADB_PORT" ping > /dev/null 2>&1 && break; sleep 1; done
fi

tested() { # part, log of go test -v: one check per test
  awk -v part="$1" '/^ *--- (PASS|FAIL|SKIP): / {if ($2 != "SKIP:") print part "\t" $3 "\t" ($2 == "PASS:") "\t1"}' "$2" >> "$RESULTS"
  if ! grep -qE '^(ok|PASS)' "$2" || grep -qE '^(FAIL|panic:|WARNING: DATA RACE)' "$2"; then printf '%s\tcompleted\t0\t1\n' "$1"; else printf '%s\tcompleted\t1\t1\n' "$1"; fi >> "$RESULTS"
}
if wants "unit integration history parallel large"; then
  say "unit and integration tests"
  JOBS=()
  if wants unit; then go test -race -v ./internal/... > "$OUT/unit.log" 2>&1 & JOBS+=($!); fi
  A='TestEngineAgainstMySQL|TestAgainstMySQL' B='TestLocksAgainstMySQL|TestAnomalies|TestHistories'
  C='TestTenants|TestOnline|TestLostServer|TestAlterCounters' D=TestTenantLimits E='Branch|Snapshot|Promote' # they mostly wait
  F='TestVector|TestText' L=TestLong # slow with the race detector
  M=TestMemory
  Q='TestCopy|TestFastLoad|TestFastDump|TestLargeInserts|TestCompressedLarge' # much data, and copies follow all changes of their source
  N='TestXA|TestPrepared' P='TestPartition|TestEvent|TestVersion|TestPackage' S='TestGIS|TestSpatial|TestGeo|TestJavaScript|TestScripts'
  G=TestHuge # needs a storage engine that is not limited to memory
  ALL=("-test.run $A" "-test.run $B" "-test.skip $A|$B|$C|$D|$E|$F|$L|$G|$M|$N|$P|$Q|$S" "-test.run $C" "-test.run $D" "-test.run $E" "-test.run $L" "-test.run $N" "-test.run $P" "-test.run $S")
  suite() { # name, first port, binary, FUNDB_TEST_PARALLEL, arguments of each process
    local i=0 args name=$1 port=$2 binary=$3 parallel=$4; shift 4
    for args in "$@"; do
      (cd test && FUNDB_TEST_PARALLEL=$parallel FDB_TEST_PORT=$((port + 10 * i)) ../scripts/with-cluster.sh "$binary" -test.v -test.timeout 1200s $args) > "$OUT/$name.$i.log" 2>&1 & JOBS+=($!)
      i=$((i + 1))
    done
  }
  if wants integration; then go test -c -o "$OUT/plain" ./test && suite integration 15600 "$OUT/plain" "" "${ALL[@]}" "-test.run $F" "-test.run $M"; fi
  if wants history; then # what sessions see and do at the same time, with all reads through the history of long transactions
    [ -f "$OUT/plain" ] || go test -c -o "$OUT/plain" ./test
    FUNDB_TEST_LONG=1 suite history 15800 "$OUT/plain" "" "-test.run $A" "-test.run $B"
  fi
  if wants parallel; then go test -race -c -o "$OUT/race" ./test && suite parallel 16000 "$OUT/race" 1 "${ALL[@]}"; fi
  wait "${JOBS[@]}"
  # These need all cores.
  if wants parallel; then suite parallel.late 16000 "$OUT/race" 1 "-test.run TestVector" "-test.run TestText" "-test.run $M"; wait "${JOBS[@]}"; fi
  if wants integration; then suite integration.late 15600 "$OUT/plain" "" "-test.run $Q"; wait "${JOBS[@]}"; fi
  if wants parallel; then suite parallel.last 16000 "$OUT/race" 1 "-test.run $Q"; wait "${JOBS[@]}"; fi
  if wants large; then # transactions with more than 10 MB of changes
    [ -f "$OUT/plain" ] || go test -c -o "$OUT/plain" ./test
    FDB_ENGINE=ssd-redwood-1 suite large 15850 "$OUT/plain" "" "-test.run ${G}Statements" "-test.run ${G}Transactions" "-test.run ${G}(Limits|ForeignKeys|Load|Status)" "-test.run ${G}Crash" "-test.run ${G}Scan|${G}Search" "-test.run ${G}(Binlog|Partitions)"
    wait "${JOBS[@]}"
  fi
  if wants unit; then tested unit "$OUT/unit.log"; fi
  for p in integration history large parallel; do
    if wants $p; then cat "$OUT/$p".*.log > "$OUT/$p.log"; tested $p "$OUT/$p.log"; fi
  done
fi

if wants kills; then
  say "killing processes of FoundationDB"
  test/regression/kills.sh "$WORK/kills" > "$OUT/kills.log" 2>&1
  tested kills "$OUT/kills.log"
fi

if wants random; then
  SEED=${SEED:-$RANDOM}
  say "random changes of tables, SEED=$SEED"
  SEED=$SEED test/regression/changes.sh "$OUT/changes" 2>&1 | tee "$OUT/changes.log"
  sed 's/^/random\t/' "$OUT/changes/changes.tsv" >> "$RESULTS"
fi

if wants "sysbench tpcc gotpcc h ch ssb ds random drivers wordpress"; then
  CLUSTER=$WORK/cluster
  scripts/cluster.sh stop "$CLUSTER"; rm -rf "$CLUSTER"; scripts/cluster.sh start "$CLUSTER" > "$OUT/cluster.log" 2>&1 || { cat "$OUT/cluster.log"; exit 1; }
  go build -o "$OUT/fundb" ./cmd/fundb || exit 1
  "$OUT/fundb" -listen "127.0.0.1:$PORT" -cluster-file "$CLUSTER/fdb.cluster" -fdb-client-threads 4 -fdb-client-library "$FDB/lib/libfdb_c.so" > "$OUT/fundb.log" 2>&1 & FUNDB_PID=$!
  sleep 3
  BENCH=()
  for p in sysbench tpcc gotpcc h ch ssb ds; do if wants $p; then BENCH+=($p); fi; done
  if wants wordpress; then # not during a benchmark, whose speed counts
    say "WordPress"
    FUNDB=127.0.0.1:$PORT MYSQL=127.0.0.1:$MYSQL_PORT test/wordpress/run.sh "$WORK/wordpress" "$OUT/wordpress" 2> "$OUT/wordpress.log" | sed 's/^/wordpress\t/' >> "$RESULTS"
  fi
  if wants random; then
    say "random statements, SEED=$SEED"
    (cd rust/reference/statements && go build -o "$OUT/statements" .) || exit 1
    "$OUT/statements" -seed "$SEED" -count "${RANDOM_COUNT:-20000}" -results "$OUT/random.tsv" "fundb=root@tcp(127.0.0.1:$PORT)/" "mysql=$MYSQL_DSN" > "$OUT/random.log" 2>&1
    sed 's/^/random\t/' "$OUT/random.tsv" >> "$RESULTS" || echo "random: no results, see $OUT/random.log" >&2
    "$OUT/statements" -explain -seed "$SEED" -count "${RANDOM_COUNT:-20000}" "fundb=root@tcp(127.0.0.1:$PORT)/" > "$OUT/plans.log" 2>&1
    printf 'random\tplans\t%d\t1\n' "$(grep -c '^different: map\[\]$' "$OUT/plans.log")" >> "$RESULTS"
  fi
  if wants drivers; then
    say "drivers"
    FUNDB=127.0.0.1:$PORT MYSQL=127.0.0.1:$MYSQL_PORT WORK="$WORK/drivers" test/drivers/run.sh "$OUT/drivers" 2> "$OUT/drivers.log" | sed 's/^/drivers\t/' >> "$RESULTS"
  fi
  # ch uses the tables of gotpcc
  if [[ " ${BENCH[*]} " = *" ch "* && " ${BENCH[*]} " != *" gotpcc "* ]]; then BENCH=(gotpcc "${BENCH[@]}"); fi
  for p in "${BENCH[@]}"; do
    say "$p"
    PORT=$PORT TPCDS=$WORK/tpcds bench/small.sh "$p" > "$OUT/$p.log" 2>&1
    python3 -I test/regression/compare.py parse "$p" "$OUT/$p.log" >> "$RESULTS"
  done
  kill -0 $FUNDB_PID 2> /dev/null; printf 'server\tstill runs\t%d\t1\n' $((1 - $?)) >> "$RESULTS"
  printf 'server\tno panics\t%d\t1\n' "$(grep -c 'panic' "$OUT/fundb.log" | awk '{print $1 == 0}')" >> "$RESULTS"
fi

if wants mtr; then
  for m in ${MTR_MODES:-mysql9.7 mysql8.0 mariadb}; do
    say "the test suite of $m"
    [ -d "$WORK/suites/$m/mysql-test" ] || test/mtr/fetch.sh "$WORK/suites/$m" "$m" > /dev/null || exit 1
    MODE=$m test/mtr/shards.sh "$WORK/suites/$m/mysql-test" "$OUT/mtr-$m" -time "${MTR_TIME:-30s}" > "$OUT/mtr-$m.log" 2>&1
    tail -1 "$OUT/mtr-$m.log" >&2
    awk -v m="$m" '$4 > 0 {print "mtr\t" m "/" $1 "\t" $2 "\t" $4}' "$OUT/mtr-$m/result.log" >> "$RESULTS"
  done
fi

python3 -I test/regression/compare.py compare ${ACCEPT:+-accept} test/regression/expected.tsv "$RESULTS" "$(IFS=,; echo "${PARTS[*]}")"
