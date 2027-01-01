#!/bin/bash
# bst.sh SEED COUNT KINDS SHOW: as st.sh, with the server of branch rust, beside its own FoundationDB
ssh -F ~/fundb-pg-ops/ssh_config rustb1 "cat > /root/w/ddl-bst.sh" <<'X'
/root/w/ddl-base-target/release/fundb -listen 127.0.0.1:15141 > /root/w/ddl-bsrv.log 2>&1 & p=$!
for i in $(seq 60); do grep -q "ready for" /root/w/ddl-bsrv.log && break; sleep 0.25; done
mysql -h127.0.0.1 -P15141 -uroot -e "create database if not exists ddl"
P=$(cat /root/secret/ref); /root/w/ddl-st -seed $1 -count $2 -kinds $3 -show $4 'fundb=root@tcp(127.0.0.1:15141)/' "my97=root:$P@tcp(127.0.0.1:3397)/?allowCleartextPasswords=true&tls=skip-verify" 2>&1 | tail -20 | cut -c1-600
kill $p; wait $p
X
ssh -F ~/fundb-pg-ops/ssh_config rustb1 ". /root/env.sh; FDB_TEST_PORT=15140 /root/w/wc.sh bash /root/w/ddl-bst.sh $*"
