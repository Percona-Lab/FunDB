#!/bin/bash
# xeach.sh [regexp]: like xtest.sh, but each test is a process of its own, 3 at a time; SERVER is the program
cd ~/fundb-rust; rsync -a --delete -e "ssh -F $HOME/fundb-pg-ops/ssh_config" --exclude .git --exclude target --exclude /build --exclude /third_party --exclude /rust . pgdev:/root/w/test/
ssh -F ~/fundb-pg-ops/ssh_config pgdev "cat > /root/w/each.sh" <<'X'
. /root/env.sh; cd /root/w/test; mkdir -p build third_party; ln -sfn /root/fundb/build/fdb build/fdb; ln -sfn /root/fundb/third_party/foundationdb third_party/foundationdb
export GOFLAGS='-buildvcs=false -p=4'; go test -c -o /root/w/it.test ./test || exit 1
export FUNDB_SERVER=${SERVER:-/root/w/fundb-go} FDB_TEST_PORT=14700 FDB_ENGINE=ssd; cd test; O=/root/w/each; rm -rf $O; mkdir $O
/root/w/it.test -test.list "${1:-.}" 2>/dev/null | grep ^Test > /root/w/list || FDB_CLUSTER_FILE=x grep -ohE '^func Test[A-Za-z0-9]+' *_test.go | sed 's/func //' | grep -v TestMain | grep -E "${1:-.}" > /root/w/list
run() { s=$(date +%s); timeout 400 /root/w/it.test -test.v -test.run "^$1\$" > /root/w/each/$1 2>&1; c=$?; r=ok; [ $c = 0 ] || r="FAIL($c)"; grep -q '^--- SKIP' /root/w/each/$1 && r=skip; echo "$r $1 $(($(date +%s)-s))s $(grep -hE '^panic|^ *[a-z_]+\.go:[0-9]+|_test.go:[0-9]+:' /root/w/each/$1 | head -1 | cut -c1-170)"; }
export -f run
../scripts/with-cluster.sh bash -c 'xargs -P 3 -I{} bash -c "run {}" < /root/w/list' > /root/w/each.txt 2>&1; echo END >> /root/w/each.txt
X
ssh -F ~/fundb-pg-ops/ssh_config pgdev "SERVER=$SERVER nohup bash /root/w/each.sh '$1' > /root/w/each.log 2>&1 &"
