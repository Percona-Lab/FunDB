#!/bin/bash
# storetest.sh DIR: all tests of the crates fdb and store, each file with a FoundationDB of its own, four at once, on rustgate (H); results H:/root/w/stores/NAME/out/*.out, NAME is the folder of DIR, so several can run at once
H=${H:-rustgate}; N=$(basename $1); S="ssh -F $HOME/fundb-pg-ops/ssh_config"; $S $H mkdir -p /root/w/stores/$N/src /root/w/stores/$N/out; rsync -a --delete --exclude target -e "$S" $1/rust/ $H:/root/w/stores/$N/src/
$S $H bash -s -- $N <<'Y'
export W=/root/w/stores/$1 P0=$((20000 + 300 * ($(echo $1 | cksum | cut -d' ' -f1) % 35)))
. /root/env.sh; cd $W/src; rm -f $W/out/*; export CARGO_TARGET_DIR=$W/target CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
cargo test -j10 --release -p fundb-store -p fundb-fdb --no-run 2>&1 | tee $W/out/build | grep -E "^error|Finished"
grep -oE "\((/[^)]*|target[^)]*)\)" $W/out/build | tr -d '()' | grep /out/ > $W/out/list; [ -s $W/out/list ] || exit 1
run() { n=$(basename $1 | sed 's/-[0-9a-f]*$//'); d=crates/store; case $n in fundb_fdb|faults|client*) [ -e crates/fdb/tests/$n.rs -o $n = fundb_fdb ] && d=crates/fdb;; esac; (cd $d; FDB_TEST_PORT=$((P0 + 10 * $2)) /root/w/wc.sh $1 > $W/out/$n.out 2>&1); }
export -f run; i=0; while read b; do i=$((i+1)); echo "$b $i"; done < $W/out/list | xargs -P4 -L1 bash -c 'run $0 $1'
for f in $W/out/*.out; do echo "$(basename $f .out): $(grep -E '^test result' $f | tail -1 | cut -c1-100)"; grep -E "FAILED|panicked" $f | head -5; done
Y
