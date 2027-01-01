#!/bin/bash
# all.sh DIR SEED [STORE]: on rustgate, at the same time: unit tests and clippy; comparison with MySQL and Go, then the live check. With a third argument the store's tests too.
[ -z "$(git -C $1 ls-files -u)" ] || { echo "unresolved conflicts in $1"; exit 1; }
cd ~/fundb-pg-ops; export H=rustgate; S="ssh -F ssh_config $H"
$S mkdir -p /root/w/quick; rsync -a --delete --exclude target -e "ssh -F ssh_config" $1/rust/ $H:/root/w/quick/
$S '. /root/env.sh; cd /root/w/quick; export CARGO_TARGET_DIR=/root/w/quick-target; set -o pipefail; cargo check -j12 --workspace --all-targets 2>&1 | grep -E -A14 "^error" | head -60; exit ${PIPESTATUS[0]}' || { echo "does not compile"; exit 1; }
O=$(mktemp -d ~/fundb-scratch/all.XXXX)
./check.sh $1 fundb-engine fundb-mysql fundb-server fundb-parser fundb-collate fundb-wire > $O/check 2>&1 & (./gate.sh $1 $2 && ./live.sh) > $O/gate 2>&1 &
[ -z "$3" ] || ./storetest.sh $1 > $O/store 2>&1 &
wait; for f in check gate store; do [ -s $O/$f ] && echo "== $f" && cat $O/$f; done; rm -r $O
