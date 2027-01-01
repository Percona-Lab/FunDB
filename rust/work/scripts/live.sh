#!/bin/bash
# live.sh: after gate.sh on rustb2: start the built server on an empty database, check variables and metrics by hand
ssh -F ~/fundb-pg-ops/ssh_config ${H:-rustb2} 'cat > /root/w/gate/live-run.sh; . /root/env.sh; FDB_TEST_PORT=14769 /root/w/wc.sh bash /root/w/gate/live-run.sh 2>&1 | grep -v "database is"' <<'Y'
/root/w/gate-src/target/release/fundb -listen 127.0.0.1:14771 -metrics-listen 127.0.0.1:14772 -user lean -auth-plugin mysql_native_password -keyspace live > /root/w/gate/live.log 2>&1 & R=$!
trap 'kill $R; wait 2>/dev/null' EXIT; sleep 3; unset MYSQL_PWD
M="mysql -h127.0.0.1 -P14771 -ulean"
$M -e "select @@version, @@sql_mode\G; create database d; create table d.t (id int primary key auto_increment, v varchar(20)); insert into d.t (v) values ('a'),('b'),('c'); select count(*) from d.t; set global max_connections=123; select @@global.max_connections; set global long_query_time=abc" ; $M -e "select @@max_connections; show variables like 'tx%'; show variables like 'transaction_iso%'"
curl -s http://127.0.0.1:14772/metrics > /root/w/gate/metrics.txt; wc -l /root/w/gate/metrics.txt; grep -vE "^#" /root/w/gate/metrics.txt | grep -E "statements|connections|memory|fdb" | head -25
Y
