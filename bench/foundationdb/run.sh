#!/usr/bin/env bash
# run.sh [latency|ranges|rewrite]...: what FoundationDB's C library does without FunDB, on a cluster of two processes
# that is made for this and removed afterwards. About a minute for each. The directory DATA has to be on the disk to test.
set -euo pipefail
cd "$(dirname "$0")/../.."
FDB=${FDB:-$PWD/build/fdb/dist} PORT=${PORT:-4780}
WORK=$(mktemp -d "${DATA:-/var/tmp}/fundb-fdb.XXXXXX")
STARTED=()
stop() { [ ${#STARTED[@]} = 0 ] || { kill "${STARTED[@]}" 2>/dev/null; wait "${STARTED[@]}" 2>/dev/null; } || true; STARTED=(); }
trap 'stop; rm -rf "$WORK"' EXIT
for p in latency ranges rewrite; do cc -O2 -I"$FDB/include" -o "$WORK/$p" "bench/foundationdb/$p.c" -L"$FDB/lib" -lfdb_c -Wl,-rpath,"$FDB/lib" -lpthread; done
cluster() { # [server knob]...
	stop; rm -rf "$WORK"/data; mkdir -p "$WORK/data"
	echo "bench:bench@127.0.0.1:$PORT" > "$WORK/fdb.cluster"
	local i=0
	for class in storage transaction; do
		"$FDB/bin/fdbserver" -p "127.0.0.1:$((PORT + i))" -c $class -C "$WORK/fdb.cluster" -d "$WORK/data/$class" -L "$WORK/data" -m 2GiB --cache-memory 400MiB "$@" > "$WORK/data/$class.out" 2>&1 &
		STARTED+=($!); i=$((i + 1))
	done
	sleep 2; "$FDB/bin/fdbcli" -C "$WORK/fdb.cluster" --exec "configure new single ssd-redwood-1" > /dev/null; sleep 4
}
[ $# -gt 0 ] || set -- latency ranges rewrite
for what; do
	case $what in
	latency)
		cluster; echo "== as it comes"; "$WORK/latency" "$WORK/fdb.cluster"
		echo "== client does not hold requests for versions back"; FDB_NETWORK_OPTION_KNOB=grv_batch_timeout=0 "$WORK/latency" "$WORK/fdb.cluster"
		cluster --knob_commit_transaction_batch_interval_from_idle=0
		echo "== and the commit proxy does not wait either"; FDB_NETWORK_OPTION_KNOB=grv_batch_timeout=0 "$WORK/latency" "$WORK/fdb.cluster" ;;
	ranges)
		cluster; for size in 50 270 2000; do for n in 1 8; do "$WORK/ranges" "$WORK/fdb.cluster" $size $n 3; done; done ;;
	rewrite)
		cluster; for how in written cleared; do echo "== $how again"; "$WORK/rewrite" "$WORK/fdb.cluster" $how 8 8; done ;;
	*) echo "latency, ranges or rewrite?" >&2; exit 2 ;;
	esac
done
