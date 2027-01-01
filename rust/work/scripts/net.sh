#!/bin/bash
# net.sh [regexp]: Go's integration tests over the network against the Rust server of a worktree, all in a folder of its own, so several can run at once.
# DIR  worktree with rust/, test/, internal/ … (~/fundb-rust)   NAME  your part (needed)   PORT  first free port for FoundationDB (needed)
# H    machine (rustgate)   PAR  tests at once (4)   WAIT=1 waits for the end. Results: H:/root/w/net/NAME/out/results.txt, one file per test beside it
D=${DIR:-$HOME/fundb-rust}; H=${H:-rustgate}; : ${NAME:?} ${PORT:?}; B=/root/w/net/$NAME; S="ssh -F $HOME/fundb-pg-ops/ssh_config"
$S $H mkdir -p $B/src; rsync -a --delete --exclude .git --exclude target --exclude /build --exclude /third_party -e "$S" $D/ $H:$B/src/ || exit 1
$S $H bash -s -- "$B" "$PORT" "${PAR:-4}" "${WAIT:-0}" "$1" <<'Y'
B=$1; P=$2; N=$3; W=$4; R=$5; . /root/env.sh; cd $B/src; mkdir -p build/fdb third_party; [ -L third_party/foundationdb ] || rm -rf "$B/src/third_party/foundationdb"; ln -sfn /root/fundb/third_party/foundationdb third_party/foundationdb; ln -sfn /root/fundb/build/fdb/dist build/fdb/dist
export CGO_CFLAGS="-I$PWD/build/fdb/dist/include" CGO_LDFLAGS="-L$PWD/build/fdb/dist/lib -lfdb_c -Wl,-rpath,$PWD/build/fdb/dist/lib" GOFLAGS=-buildvcs=false
(go test -c -o $B/tests ./test 2>&1 | grep -v "^go: down"; [ ${PIPESTATUS[0]} = 0 ] || touch $B/bad) & (cd rust; CARGO_TARGET_DIR=$B/target CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 cargo build -j8 --release -p fundb-server 2>&1 | grep -E -A9 '^error|Finished'; [ ${PIPESTATUS[0]} = 0 ] || touch $B/bad) & wait
[ ! -e $B/bad ] || { rm $B/bad; echo "does not build"; exit 1; }
cp $B/target/release/fundb $B/fundb; export TESTS=$B/tests OUT=$B/out PAR=$N PORT=$P
if [ $W = 1 ]; then test/each.sh $B/fundb "$R" | grep -v "^skip" | cut -c1-230; else nohup test/each.sh $B/fundb "$R" > $B/console 2>&1 & echo started; fi
Y
