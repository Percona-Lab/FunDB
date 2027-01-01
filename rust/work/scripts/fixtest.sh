#!/bin/bash
# run tests of long and large transactions of ~/fundb-fix-moved on pgdev, two groups at once
cd ~/fundb-fix-moved; rsync -a --delete -e "ssh -F $HOME/fundb-pg-ops/ssh_config" --exclude .git --exclude /build --exclude /third_party . pgdev:/root/w/fix/
ssh -F ~/fundb-pg-ops/ssh_config pgdev '. /root/env.sh; cd /root/w/fix; mkdir -p build third_party; ln -sfn /root/fundb/build/fdb build/fdb; ln -sfn /root/fundb/third_party/foundationdb third_party/foundationdb; export GOFLAGS="-buildvcs=false -p=4"; gofmt -l internal test; go vet ./internal/fdb ./test && go test -c -o /root/w/fix.test ./test && cd test || exit 1
FDB_TEST_PORT=14800 ../scripts/with-cluster.sh /root/w/fix.test -test.v -test.run "^(TestClient|TestMovedWhileRead|TestLong.*|TestXALong|TestResultsWithoutLong|TestCompressedLarge|TestXAHuge.*)$" > /root/w/fix1.out 2>&1 &
FDB_TEST_PORT=14900 ../scripts/with-cluster.sh /root/w/fix.test -test.v -test.run "^TestHuge.*$" > /root/w/fix2.out 2>&1 &
FDB_TEST_PORT=15000 FUNDB_TEST_LONG=1 ../scripts/with-cluster.sh /root/w/fix.test -test.v -test.run "^(TestClient|TestLong.*|TestHugeTransactions|TestMovedWhileRead)$" > /root/w/fix3.out 2>&1 &
wait; for i in 1 2 3; do echo "== $i"; grep -acE "^--- PASS" /root/w/fix$i.out; grep -aE "^--- SKIP|^ *--- FAIL|^panic|^FAIL|^PASS" /root/w/fix$i.out | cut -c1-150; done; grep -ah "_test.go.*" /root/w/fix?.out | tr -d "\000" | grep -av "MYSQL_DSN" | cut -c1-180 | tail -n 25'
