#!/bin/bash
# check.sh DIR [crates…]: build and test the Rust crates of a worktree on rustb1 in /root/w/main (all but store and wire by default)
D=$1; shift; P=${*:-fundb-engine fundb-mysql fundb-server}; S="ssh -F $HOME/fundb-pg-ops/ssh_config"; H=${H:-rustb1}
$S $H mkdir -p /root/w/main; rsync -a --delete --exclude target -e "$S" $D/rust/ $H:/root/w/main/
$S $H "cd /root/w/main; . /root/env.sh; export CARGO_TARGET_DIR=/root/w/check-target CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 CARGO_PROFILE_RELEASE_DEBUG=1 CARGO_INCREMENTAL=1; p='$(printf -- '-p %s ' $P)'; cargo fmt --all --check | head -5; cargo test -j\$((\$(nproc)*3/4)) --release \$p --no-run 2>&1 | grep -E '^(error|warning)|Finished'; FDB_TEST_PORT=14730 /root/w/wc.sh cargo test --no-fail-fast --release \$p 2>&1 | grep -E 'FAILED|^error|panicked|^test result: .* [1-9][0-9]* passed'; cargo clippy -j\$((\$(nproc)*3/4)) --all-targets 2>&1 | grep -E '^(warning|error)' | sort | uniq -c; echo CHECKED"
