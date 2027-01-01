#!/bin/bash
# quick.sh DIR: does it compile, is it formatted; on rustgate, a few seconds
cd ~/fundb-pg-ops; S="ssh -F ssh_config rustgate"; rsync -a --delete --exclude target -e "ssh -F ssh_config" $1/rust/ rustgate:/root/w/quick/
$S '. /root/env.sh; cd /root/w/quick; export CARGO_TARGET_DIR=/root/w/quick-target; cargo fmt --all --check | head -12; cargo check -j12 --workspace --all-targets 2>&1 | grep -E -A18 "^error|Finished" | head -80'
