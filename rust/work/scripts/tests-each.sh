#!/bin/bash
# tests-each.sh name mode [regexp]: run each matching test as a process of its own, after tests-sync.sh: PAR (3) at a time,
# each test with a FoundationDB cluster of its own (ports PORT, PORT+1, ...; 14600).
# mode: out (FUNDB_SERVER) or in. Results in pgdev:/root/w/tests-out/name.txt, outputs in name/.
ssh -F ~/fundb-pg-ops/ssh_config pgdev "cat > /root/w/tests-each-$1.sh" <<'Y'
N=$1 M=$2 R=${3:-.}
. /root/env.sh; cd /root/w/tests-src/test; export O=/root/w/tests-out/$N; rm -rf $O $O.*; mkdir -p $O
cp /root/w/tests-it $O.it; cp /root/w/tests-fundb $O.fundb
export FDB_ENGINE=${ENGINE:-ssd} FUNDB_BINARY=$O.fundb; [ $M = out ] && export FUNDB_SERVER=$O.fundb
grep -ohE '^func Test[A-Za-z0-9]+' *_test.go | sed 's/func //' | grep -v TestMain | grep -E "$R" > $O.list
run() { if [ -n "$CALM" ]; then for i in $(seq 240); do [ $(cut -d. -f1 /proc/loadavg) -lt 4 ] && break; sleep 5; done; fi; s=$(date +%s); ../scripts/with-cluster.sh timeout 900 $O.it -test.v $ARGS -test.run "^$1\$" > $O/$1 2>&1; c=$?; r=ok; [ $c = 0 ] || r="FAIL($c)"; grep -q '^--- SKIP' $O/$1 && r=skip; echo "$r $1 $(($(date +%s)-s))s $([ $r = ok ] || grep -hE '^panic|_test.go:[0-9]+:' $O/$1 | head -1 | cut -c1-200)"; }
worker() { while :; do t=$(flock $O.lock sh -c "head -1 $O.list; sed -i 1d $O.list"); [ -n "$t" ] || break; run $t; done; }
export ARGS CALM; export -f run worker
for i in $(seq 0 $((${PAR:-3}-1))); do FDB_TEST_PORT=$((${PORT:-14600}+i)) bash -c worker >> $O.txt 2>&1 & done; wait; echo END >> $O.txt; rm $O.it $O.fundb
Y
ssh -F ~/fundb-pg-ops/ssh_config pgdev "CALM=$CALM ENGINE=$ENGINE ARGS=$ARGS PAR=$PAR PORT=$PORT nohup bash /root/w/tests-each-$1.sh '$1' '$2' '$3' > /root/w/tests-out/$1.log 2>&1 &"
