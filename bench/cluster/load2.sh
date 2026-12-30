#!/bin/bash
# load2.sh SYSTEM...    creates and loads fundb, oceanbase, tidb on empty nodes, one after the other
P=$(cat /root/.pw); R=/root/results; W=${WAREHOUSES:-200}
load() { s=$SECONDS; ssh -n router2 "ulimit -n 100000; /root/bin/go-tpc tpcc prepare -d mysql -H 10.77.0.10 -P $2 -U $3 -p $P -D tpcc --warehouses $W -T 64 --no-check" > $R/load-$1.log 2>&1; echo "$1 rc=$? $((SECONDS-s))s"; }
T="warehouse district customer history new_order orders order_line stock item"
for s in "$@"; do case $s in
fundb) bash fdb.sh new > $R/fdb.log 2>&1; bash sys.sh start fundb
  mysql -h127.0.0.1 -P3306 -utpcc -p$P --get-server-public-key -e "create database tpcc" 2>/dev/null; load fundb 3306 tpcc; bash sys.sh stop fundb ;;
oceanbase) mysql -h10.77.0.11 -P2881 -uroot@bench -e "create user tpcc identified by '$P'; grant all on *.* to tpcc" ; mysql -h10.77.0.11 -P2881 -uroot@bench < ob_schema.sql || exit 1
  load oceanbase 2883 tpcc@bench
  for t in $T; do mysql -h10.77.0.11 -P2881 -uroot@bench tpcc -e "analyze table $t"; done; bash sys.sh stop oceanbase ;;
tidb) export PATH=$PATH:/root/.tiup/bin; tiup cluster deploy cmp v8.5.8 tidb.yaml --yes -i /root/.ssh/id_ed25519 > $R/tidb-deploy.log 2>&1; bash sys.sh start tidb
  mysql -h127.0.0.1 -P4000 -uroot -e "create user tpcc@'%' identified by '$P'; grant all on *.* to tpcc@'%'; create database tpcc"; load tidb 4000 tpcc
  for t in $T; do mysql -h127.0.0.1 -P4000 -uroot tpcc -e "analyze table $t"; done; bash sys.sh stop tidb ;;
esac; done; echo LOAD2 DONE
