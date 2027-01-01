#!/bin/bash
# format on rustb1, take the sources back, clippy
D=$(cd $(dirname $0); pwd); cd ~/fundb-rs/ddl; $D/r.sh "cargo fmt; cargo clippy -j4 --all-targets 2>&1 | grep -A14 '^error\|^warning' | head -${1:-80}"
ssh -F ~/fundb-pg-ops/ssh_config rustb1 "cd /root/w/ddl && tar cf - \$(git ls-files 'rust/crates/*.rs' 2>/dev/null || find rust/crates -name '*.rs' -not -path '*/target/*' -not -path 'rust/crates/parser/*')" | tar xf - -C ~/fundb-rs/ddl; git -C ~/fundb-rs/ddl status --short
