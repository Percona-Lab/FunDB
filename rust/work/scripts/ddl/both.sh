#!/bin/bash
# both.sh < sql: my97 (or $REF: my80, ma123) against the Rust server, with the same client
D=$(dirname $0); S="ssh -F $HOME/fundb-pg-ops/ssh_config rustb1"
(echo "drop database if exists ddl; create database ddl; use ddl;"; cat) | $S "cat > /root/w/ddl-q.sql; export MYSQL_PWD=\$(cat /root/secret/ref); stdbuf -oL mysql -h127.0.0.1 -P${PORT:-3397} -uroot -N -r -f --default-character-set=utf8mb4 < /root/w/ddl-q.sql > /root/w/ddl-a.out 2>&1; unset MYSQL_PWD; stdbuf -oL mysql -h127.0.0.1 -P15110 -uroot -N -r -f --default-character-set=utf8mb4 < /root/w/ddl-q.sql > /root/w/ddl-b.out 2>&1; cd /root/w; sed -i 's/^ERROR \([0-9]*\) \(([^)]*)\) at line \([0-9]*\)/E\3 \1 \2/; s/ENGINE=\(InnoDB\|FoundationDB\)/ENGINE=E/g' ddl-a.out ddl-b.out; diff ddl-a.out ddl-b.out && echo SAME"
