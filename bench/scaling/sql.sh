#!/bin/bash
# sql.sh start|stop N [ARGS]    N FunDB servers, on router, s2, s3; run on router
H=(router s2 s3); case $1 in
stop) for h in ${H[@]}; do ssh -n $h 'pkill -x fundb; while pgrep -x fundb >/dev/null; do sleep 0.2; done' & done; wait ;;
start) for i in $(seq 0 $(($2-1))); do h=${H[$i]}; a=(10.77.0.10 10.77.0.21 10.77.0.22); scp -q /root/fdb.cluster $h:/root/; ssh -n $h "ulimit -n 100000; LD_LIBRARY_PATH=/root/fdb/lib FUNDB_PASSWORD=$(cat /root/.pw) nohup /root/bin/fundb -user tpcc -listen 0.0.0.0:3306 ${PEERS:+-peer-listen ${a[$i]}:3307} -cluster-file /root/fdb.cluster -fdb-client-threads 7 -fdb-client-library /root/fdb/lib/libfdb_c.so ${@:3} > /root/fundb.log 2>&1 < /dev/null &" & done; wait; sleep 4
  for a in 10.77.0.10 10.77.0.21 10.77.0.22; do MYSQL_PWD=$(cat /root/.pw) mysql -h$a -utpcc --get-server-public-key -e "select 1" >/dev/null 2>&1; done   # so that sysbench can log in without TLS
  true ;;
esac
