#!/bin/bash
# build the release server on rustb1 and restart mine; fails if it does not build
cd $(dirname $0); timeout ${T:-900} ./r.sh "cargo build --release -j4 > /root/w/ddl-b.log 2>&1 || { grep -E '^(error|warning)' -A9 /root/w/ddl-b.log | head -${1:-70}; exit 1; }; /root/w/ddl-srv.sh >/dev/null"
