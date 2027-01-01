#!/bin/bash
# tests-rust.sh [regexp]: build the Rust server of DIR (default ~/fundb-rust) and run the integration tests of ~/fundb-rust against it on pgdev.
# Results while it runs and afterwards: pgdev:/root/w/tests-out/${NAME:-rust}/results.txt. GO=1 takes the Go program instead. PAR (3), PORT (14600)
D=${DIR:-$HOME/fundb-rust}; S="ssh -F $HOME/fundb-pg-ops/ssh_config"; O=/root/w/tests-out/${NAME:-rust}
~/fundb-pg-ops/tests-sync.sh || exit 1
if [ -n "$GO" ]; then P=/root/w/tests-fundb; else P=/root/w/tests-rust-target/release/fundb
$S pgdev mkdir -p /root/w/tests-rust; rsync -a --delete --exclude target -e "$S" $D/rust/ pgdev:/root/w/tests-rust/
$S pgdev ". /root/env.sh; PATH=/root/.cargo/bin:\$PATH; cd /root/w/tests-rust; export CARGO_TARGET_DIR=/root/w/tests-rust-target CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16; cargo build -j4 --release -p fundb-server 2>&1 | grep -E '^error|Finished'; exit \${PIPESTATUS[0]}" || exit 1; fi
$S pgdev "mkdir -p $O.bin; cp $P /root/w/tests-it $O.bin/; . /root/env.sh; cd /root/w/tests-src; FUNDB_BINARY=/root/w/tests-fundb TESTS=$O.bin/tests-it OUT=$O PAR=${PAR:-3} PORT=${PORT:-14600} nohup test/each.sh $O.bin/$(basename $P) '$1' > $O.console 2>&1 & sleep 1; echo started"
