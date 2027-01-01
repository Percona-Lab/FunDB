#!/bin/bash
# go.sh FILE...: formats, builds, restarts the server and compares the files with MySQL
D=$(dirname $0); $D/fmt.sh 70 | grep -v "^ M\|^??\|^MM\|^A"
$D/bg.sh b "cargo build --release -j4 2>&1 | grep -A9 ^error; /root/w/ddl-srv.sh"
for i in 1 2 3 4; do o=$($D/w.sh b 30); echo "$o" | grep -q "^DONE" && break; done; echo "$o" | grep -v "^ready\|^DONE"
for f in "$@"; do echo "== $f"; $D/both.sh < $D/$f; done
