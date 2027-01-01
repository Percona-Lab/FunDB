#!/bin/bash
# tm.sh "sql" ...: average time of statements on my server
for q in "$@"; do for i in $(seq 200); do echo "$q;"; done > /tmp/ddlq; s=$(date +%s%N); mysql -N -h127.0.0.1 -P15110 -uroot ddl < /tmp/ddlq > /dev/null; e=$(date +%s%N); echo "$(( (e-s)/200000 )) us $q"; done
