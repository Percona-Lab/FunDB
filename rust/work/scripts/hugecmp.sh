#!/bin/bash
# the tests of huge transactions with (fix) and without (base) the change, one pair at a time; results in /root/w/hc.txt
ssh -F ~/fundb-pg-ops/ssh_config pgdev '. /root/env.sh; cd /root/w; rm -f hc.txt; [ -d base ] || cp -r fix base; cd base && rm -f test/over_test.go && cp /root/fundb/internal/fdb/{over,past}.go internal/fdb/ && export GOFLAGS="-buildvcs=false -p=4" && go test -c -o /root/w/base.test ./test && cd test || exit 1
n=0; for t in TestHugeStatements TestHugeLoad TestHugeLimits TestHugeTransactions TestHugePartitions; do for v in base fix; do n=$((n+1))
( cd /root/w/$v/test; FDB_TEST_PORT=$((14800+n)) ../scripts/with-cluster.sh /root/w/$v.test -test.v -test.run "^$t\$" > /root/w/hc-$t-$v.out 2>&1; echo "$v $t $(grep -aE "^--- (PASS|FAIL)" /root/w/hc-$t-$v.out | head -1)" >> /root/w/hc.txt ) & done; wait; done; echo END >> /root/w/hc.txt; sort -k2 /root/w/hc.txt; grep -ah "_test.go.*" /root/w/hc-*.out | grep -av DSN | cut -c1-250'
