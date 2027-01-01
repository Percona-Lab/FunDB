#!/bin/bash
# on rustb1: (re)start ddl's server on 15110 beside FDB on 15100
. /root/env.sh
mkdir -p /root/w/ddl-srv; cd /root/w/ddl-srv
if [ -f pid ]; then p=$(cat pid); kill $p 2>/dev/null; for i in $(seq 40); do kill -0 $p 2>/dev/null || break; sleep 0.25; done; kill -9 $p 2>/dev/null; fi
if ! [ -f fdb.pid ] || ! kill -0 $(cat fdb.pid) 2>/dev/null; then
  rm -rf data; 
  cat > hold.sh <<'H'
echo $FDB_CLUSTER_FILE > /root/w/ddl-srv/cluster; exec sleep 100000
H
  FDB_TEST_PORT=15100 setsid nohup /root/w/wc.sh bash hold.sh > fdb.log 2>&1 &
  echo $! > fdb.pid; rm -f cluster; for i in $(seq 60); do [ -s cluster ] && break; sleep 0.5; done
fi
export FDB_CLUSTER_FILE=$(cat cluster)
setsid nohup /root/w/ddl-target/release/fundb -listen 127.0.0.1:15110 $FLAGS > log 2>&1 &
echo $! > pid; for i in $(seq 40); do grep -q "ready for" log && break; sleep 0.25; done; tail -3 log
mysql -h127.0.0.1 -P15110 -uroot -e "create database if not exists ddl"
