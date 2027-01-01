#!/bin/bash
# sync and run on rustb1
set -o pipefail
S="ssh -F $HOME/fundb-pg-ops/ssh_config"
[ "$1" = -n ] && shift || rsync -a --delete -e "$S" --exclude target --exclude .git --exclude /build --exclude /third_party $HOME/fundb-rs/ddl/ rustb1:/root/w/ddl/
$S rustb1 ". /root/env.sh; export CARGO_TARGET_DIR=/root/w/ddl-target; cd /root/w/ddl/rust; $1"
