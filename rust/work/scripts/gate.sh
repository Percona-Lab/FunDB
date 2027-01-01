#!/bin/bash
# gate.sh DIR SEED…: on rustb2, beside check.sh on rustb1: differential test of the merged state against MySQL 9.7 (own container gate97) and Go 27.1.1, two seeds at once
D=$1; shift; H=${H:-rustb2}; S="ssh -F $HOME/fundb-pg-ops/ssh_config"
$S $H mkdir -p /root/w/gate-src; rsync -a --delete --exclude target -e "$S" $D/rust/ $H:/root/w/gate-src/
$S $H bash -s -- "$@" <<'X'
. /root/env.sh; cd /root/w/gate-src; P=$(cat /root/secret/ref); mkdir -p /root/w/gate
docker start gate97 >/dev/null 2>&1 || docker run -d --name gate97 -p 127.0.0.1:3497:3306 --memory 2g -e MYSQL_ROOT_PASSWORD="$P" mysql:9.7 --local-infile=1 >/dev/null
cargo build -j6 --release -p fundb-server 2>&1 | grep -E "^error|Finished"; [ ${PIPESTATUS[0]} = 0 ] || { echo "server does not build"; exit 1; }; (cd reference/statements && go vet . && go build -o /root/w/gate/diff .) || { echo "tool does not build"; exit 1; }
for i in $(seq 40); do MYSQL_PWD=$P mysql -h127.0.0.1 -P3497 -uroot -e "SELECT 1" >/dev/null 2>&1 && break; sleep 1; done
cat > /root/w/gate/run.sh <<'Y'
cd /root/w/gate; A="-user lean -auth-plugin mysql_native_password"; B=$((14740 + 10 * $1))
RUST_BACKTRACE=1 /root/w/gate-src/target/release/fundb -listen 127.0.0.1:$((B+1)) $A -keyspace rust > r$1.log 2>&1 & R=$!
LD_LIBRARY_PATH=/root/go27/fundb-27.1.1-linux-amd64/lib/fundb /root/go27/fundb-27.1.1-linux-amd64/bin/fundb -listen 127.0.0.1:$((B+2)) $A -keyspace go > g$1.log 2>&1 & G=$!
trap 'kill $R $G; wait 2>/dev/null' EXIT; sleep 3
timeout 300 ./diff -seed $2 -count 3000 "rust=lean@tcp(127.0.0.1:$((B+1)))/" "go=lean@tcp(127.0.0.1:$((B+2)))/" "mysql=root:$(cat /root/secret/ref)@tcp(127.0.0.1:3497)/" > out$1.txt 2>&1
echo "exit $?"; echo "seed $2: $(tail -n 3 out$1.txt | paste -sd" ")"; grep -A8 panicked r$1.log | head -20
Y
for s in ${@:-71}; do FDB_TEST_PORT=14749 /root/w/wc.sh bash /root/w/gate/run.sh 0 $s 2>&1 | grep -vE "database is|^$"; done
X
